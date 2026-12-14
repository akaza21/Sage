//! Root `WorkbenchView` hosting the `40px` TitleBar, active Agent or Editor view
//! on the `#09090A` Linear Charcoal tray, collapsible inset `TerminalDock`, and `OverlayHost`.
//!
//! All global shortcuts are registered as idiomatic GPUI `actions!` bound to the
//! `"Workbench"` key context so focused inputs/editors/terminals handle keys first.

pub mod chat_search;
pub mod chat_search_text;
pub mod close_guard;
pub mod commands;
mod keybindings;
mod lightbox;
mod lightbox_thumbs;
mod onboarding;
mod onboarding_cards;
mod overlay_parts;
mod overlays;
mod overview;
mod overview_actions;
mod overview_git;
mod overview_goal;
mod overview_sections;
mod overview_tasks;
mod quick_open;
mod shell_sig;
pub mod single_instance;
pub(crate) mod splitter;
mod titlebar;
mod titlebar_parts;
pub mod tray;
pub mod window_placement;
mod workbench_actions;

use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, InteractiveElement as _, IntoElement,
    MouseButton, ParentElement as _, Render, Styled as _, Subscription, Window, div,
    prelude::FluentBuilder as _,
};
use gpui_component::v_flex;
use sage_domain::chat::WorkbenchWindowMode;

use crate::agent::AgentView;
use crate::editor::EditorView;
use crate::state::{ActiveOverlay, RightPaneLens, WorkbenchState};
use crate::terminal::TerminalDock;
use crate::theme::UI_FONT_FAMILY;

pub use self::chat_search::{ChatSearchHitRow, search_chats_full_text};
pub use self::chat_search_text::{
    chat_search_empty_label, clean_search_snippet_markdown, find_case_insensitive_match_ranges,
};
pub use self::commands::{COMMANDS, CommandId, CommandSpec, filter_commands};
use self::keybindings::WORKBENCH_KEY_CONTEXT;
pub(crate) use self::keybindings::platform_chord;
pub use self::keybindings::{
    DismissOverlay, FindInChat, NavigateBack, NavigateForward, NewChat, OpenChatSearch,
    OpenCommandPalette, OpenQuickOpen, OpenSettings, QuitApp, SwitchToAgentMode,
    SwitchToEditorMode, ToggleOverview, ToggleRightPane, ToggleSidebar, ToggleTerminal,
    ToggleTheme, ToggleWindowMode, register_keybindings,
};
use self::overlays::OverlayHost;
pub(crate) use self::overview::render_overview_popover;
use self::shell_sig::ShellRenderSig;
pub use self::titlebar_parts::display_chat_title;

fn focus_tracks_terminal_open(s: &WorkbenchState) -> bool {
    s.terminal_open
        || (s.window_mode == WorkbenchWindowMode::Agent
            && s.right_pane_open
            && s.right_pane_lens == RightPaneLens::Terminal)
}

pub struct WorkbenchView {
    pub(super) state: Entity<WorkbenchState>,
    agent_view: Entity<AgentView>,
    editor_view: Entity<EditorView>,
    terminal_dock: Entity<TerminalDock>,
    overlay_host: Entity<OverlayHost>,
    focus_handle: FocusHandle,
    saved_focus: Option<FocusHandle>,
    was_terminal_open: bool,
    was_chat_find_open: bool,
    was_lightbox_open: bool,
    last_overlay: Option<ActiveOverlay>,
    last_overview_chat_id: Option<String>,
    last_overview_proj_rev: u64,
    last_active_project_id: Option<String>,
    last_mode: WorkbenchWindowMode,
    last_shell_sig: ShellRenderSig,
    last_tray_turn_sig: (u64, u64, usize),
    last_tray_active_turns: usize,
    pub(super) last_window_placement: Option<sage_workbench_store::WindowPlacement>,
    pub(super) pending_window_placement: Option<sage_workbench_store::WindowPlacement>,
    pub(super) window_placement_save_task: Option<gpui::Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl WorkbenchView {
    pub fn new(state: Entity<WorkbenchState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let initial = state.read(cx);
        let was_terminal_open = focus_tracks_terminal_open(initial);
        let was_chat_find_open = initial.chat_find_open;
        let was_lightbox_open = initial.lightbox.is_some();
        let last_overlay = initial.overlay;
        let last_active_project_id = initial.active_project.as_ref().map(|p| p.id.clone());
        let last_mode = initial.window_mode;
        let last_shell_sig = ShellRenderSig::capture(initial);
        let initial_popover_sig = crate::popover::PopoverContextSig::capture(initial);
        let last_tray_turn_sig = (
            initial.projection_revision,
            initial.rail_revision,
            initial.pending_send_turns.len(),
        );
        let last_tray_active_turns = initial.active_turn_count();
        crate::popover::PopoverDismissRegistry::sync_context(initial_popover_sig, cx);
        let activation_sub = cx.observe_window_activation(window, |_, window, cx| {
            let active = window.is_window_active();
            sage_acp_core::visibility::set_window_minimized(!active);
            if !active {
                crate::popover::PopoverDismissRegistry::dismiss_all(cx);
            }
        });
        let bounds_sub = cx.observe_window_bounds(window, |this, window, cx| {
            window_placement::schedule_debounced_window_placement(this, window, cx);
        });
        let appearance_sub = cx.observe_window_appearance(window, |this, window, cx| {
            crate::theme::sync_system_appearance(window);
            let s = this.state.read(cx);
            if s.theme == sage_workbench_store::UiTheme::System {
                let (theme, preset) = (s.theme, s.dark_preset);
                crate::theme::apply_sage_theme_preset(theme, preset, Some(window), cx);
                cx.notify();
            }
        });
        let state_sub = cx.observe_in(&state, window, |this, state, window, cx| {
            let (
                overlay,
                terminal_open,
                chat_find_open,
                lightbox_open,
                mode,
                active_proj_id,
                overview_chat,
                proj_rev,
                tray_turn_sig,
                next_shell_sig,
                popover_sig,
            ) = {
                let snap = state.read(cx);
                (
                    snap.overlay,
                    focus_tracks_terminal_open(snap),
                    snap.chat_find_open,
                    snap.lightbox.is_some(),
                    snap.window_mode,
                    snap.active_project.as_ref().map(|p| p.id.clone()),
                    (snap.overlay == Some(ActiveOverlay::Overview))
                        .then(|| snap.active_chat_id.clone())
                        .flatten(),
                    snap.projection_revision,
                    (
                        snap.projection_revision,
                        snap.rail_revision,
                        snap.pending_send_turns.len(),
                    ),
                    ShellRenderSig::capture(snap),
                    crate::popover::PopoverContextSig::capture(snap),
                )
            };
            crate::popover::PopoverDismissRegistry::sync_context(popover_sig, cx);
            if this.last_tray_turn_sig != tray_turn_sig {
                this.last_tray_turn_sig = tray_turn_sig;
                let active = state.read(cx).active_turn_count();
                if active != this.last_tray_active_turns {
                    this.last_tray_active_turns = active;
                    if let Some(tray) = cx.try_global::<tray::TrayController>() {
                        tray.0.update_active_turns(active);
                    }
                }
            }
            if this.last_active_project_id != active_proj_id {
                this.last_active_project_id = active_proj_id;
                state.update(cx, |s, cx| s.refresh_active_repositories_if_needed(cx));
            }

            let mode_changed = this.last_mode != mode;
            let terminal_closed = this.was_terminal_open && !terminal_open;
            let find_closed = this.was_chat_find_open && !chat_find_open;
            let lightbox_opened = !this.was_lightbox_open && lightbox_open;
            let overlay_opened = this.last_overlay.is_none() && overlay.is_some();
            let overlay_closed = this.last_overlay.is_some() && overlay.is_none();
            let overlay_swapped =
                this.last_overlay.is_some() && overlay.is_some() && this.last_overlay != overlay;
            let non_input_overlay = matches!(
                overlay,
                Some(
                    ActiveOverlay::SettingsModal
                        | ActiveOverlay::Overview
                        | ActiveOverlay::ConfirmQuit
                )
            );
            if overlay == Some(ActiveOverlay::Overview)
                && (this.last_overlay != Some(ActiveOverlay::Overview)
                    || this.last_overview_chat_id != overview_chat
                    || this.last_overview_proj_rev != proj_rev)
            {
                overview_actions::refresh_overview_terminals(&state, cx);
                state.update(cx, |s, cx| s.refresh_active_repositories_if_needed(cx));
                this.last_overview_proj_rev = proj_rev;
            }
            if lightbox_opened {
                window.focus(&this.focus_handle, cx);
            }
            if overlay_opened {
                this.saved_focus = window.focused(cx);
            }
            if find_closed && overlay.is_some() {
                this.saved_focus = None;
            }
            if mode_changed {
                this.saved_focus = None;
                if overlay.is_none() || non_input_overlay {
                    window.focus(&this.focus_handle, cx);
                }
            } else if overlay_closed {
                let saved = this.saved_focus.take();
                let was_overview = this.last_overlay == Some(ActiveOverlay::Overview);
                let restore_allowed = !was_overview
                    || window
                        .focused(cx)
                        .is_none_or(|cur| cur == this.focus_handle);
                if restore_allowed {
                    let saved_is_closed_terminal = !terminal_open
                        && saved
                            .as_ref()
                            .is_some_and(|h| this.terminal_dock.read(cx).is_focus_handle(h));
                    let target = if saved_is_closed_terminal {
                        this.focus_handle.clone()
                    } else {
                        saved.unwrap_or_else(|| this.focus_handle.clone())
                    };
                    window.focus(&target, cx);
                }
            } else if (overlay_opened || overlay_swapped) && non_input_overlay {
                window.focus(&this.focus_handle, cx);
            } else if terminal_closed {
                if this.terminal_dock.read(cx).has_focus(window) || window.focused(cx).is_none() {
                    window.focus(&this.focus_handle, cx);
                }
            } else if find_closed && overlay.is_none() {
                window.focus(&this.focus_handle, cx);
            }

            this.was_terminal_open = terminal_open;
            this.was_chat_find_open = chat_find_open;
            this.was_lightbox_open = lightbox_open;
            this.last_overlay = overlay;
            this.last_overview_chat_id = overview_chat;
            this.last_mode = mode;
            if this.last_shell_sig != next_shell_sig {
                this.last_shell_sig = next_shell_sig;
                cx.notify();
            }
        });
        let terminal_dock = cx.new(|cx| TerminalDock::new(state.clone(), window, cx));
        let agent_view =
            cx.new(|cx| AgentView::new(state.clone(), terminal_dock.clone(), window, cx));
        let editor_view =
            cx.new(|cx| EditorView::new(state.clone(), terminal_dock.clone(), window, cx));
        let overlay_host = cx.new(|cx| OverlayHost::new(state.clone(), window, cx));
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);
        state.update(cx, |s, cx| s.refresh_active_repositories_if_needed(cx));

        Self {
            state,
            agent_view,
            editor_view,
            terminal_dock,
            overlay_host,
            focus_handle,
            saved_focus: None,
            was_terminal_open,
            was_chat_find_open,
            was_lightbox_open,
            last_overlay,
            last_overview_chat_id: None,
            last_overview_proj_rev: 0,
            last_active_project_id,
            last_mode,
            last_shell_sig,
            last_tray_turn_sig,
            last_tray_active_turns,
            last_window_placement: None,
            pending_window_placement: None,
            window_placement_save_task: None,
            _subscriptions: vec![activation_sub, bounds_sub, appearance_sub, state_sub],
        }
    }

    /// Exposes the root workbench focus handle (used by contract tests).
    pub fn focus_handle(&self) -> FocusHandle {
        self.focus_handle.clone()
    }

    /// Exposes the terminal dock focus handle (used by contract tests).
    pub fn terminal_focus_handle(&self, cx: &App) -> FocusHandle {
        self.terminal_dock.read(cx).focus_handle()
    }

    pub fn composer_snapshot(
        &self,
        secondary: bool,
        cx: &App,
    ) -> (FocusHandle, String, bool, bool) {
        self.agent_view.read(cx).composer_snapshot(secondary, cx)
    }

    pub fn primary_composer_textarea(
        &self,
        cx: &App,
    ) -> Entity<gpui_component::input::TextareaState> {
        self.agent_view.read(cx).primary_composer_textarea(cx)
    }
}

impl Render for WorkbenchView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let snap = self.state.read(cx);
        let palette = snap.palette();
        let mode = snap.window_mode;
        let show_overlay_layer = snap.overlay.is_some()
            || snap.lightbox.is_some()
            || !snap.toasts.is_empty()
            || snap.undo_archive.is_some();

        v_flex()
            .size_full()
            .relative()
            .bg(palette.window)
            .text_color(palette.text_primary)
            .font_family(UI_FONT_FAMILY)
            .key_context(WORKBENCH_KEY_CONTEXT)
            .track_focus(&self.focus_handle)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    if !this.focus_handle.contains_focused(window, cx) {
                        window.focus(&this.focus_handle, cx);
                    }
                }),
            )
            .capture_any_mouse_up(|_, _, cx| {
                cx.defer(crate::popover::PopoverDismissRegistry::clear_outside_dismiss);
            })
            .on_key_down(cx.listener(Self::on_workbench_key_down))
            .on_action(cx.listener(Self::on_dismiss))
            .on_action(cx.listener(Self::on_toggle_sidebar))
            .on_action(cx.listener(Self::on_toggle_right_pane))
            .on_action(cx.listener(Self::on_toggle_mode))
            .on_action(cx.listener(|this, _: &SwitchToAgentMode, _, cx| {
                this.state.update(cx, |s, cx| {
                    s.set_window_mode(WorkbenchWindowMode::Agent, cx)
                });
            }))
            .on_action(cx.listener(|this, _: &SwitchToEditorMode, _, cx| {
                this.state.update(cx, |s, cx| {
                    s.set_window_mode(WorkbenchWindowMode::Editor, cx)
                });
            }))
            .on_action(cx.listener(Self::on_new_chat))
            .on_action(cx.listener(Self::on_find_in_chat))
            .on_action(cx.listener(|this, _: &OpenQuickOpen, _, cx| {
                this.open_overlay(ActiveOverlay::QuickOpen, cx)
            }))
            .on_action(cx.listener(|this, _: &OpenCommandPalette, _, cx| {
                this.open_overlay(ActiveOverlay::CommandPalette, cx)
            }))
            .on_action(cx.listener(|this, _: &OpenChatSearch, _, cx| {
                this.open_overlay(ActiveOverlay::ChatSearch, cx)
            }))
            .on_action(cx.listener(Self::on_toggle_overview))
            .on_action(cx.listener(|this, _: &ToggleTerminal, _, cx| {
                this.state.update(cx, |s, cx| s.toggle_terminal(cx));
            }))
            .on_action(cx.listener(|this, _: &OpenSettings, _, cx| {
                this.state.update(cx, |s, cx| s.open_settings(cx))
            }))
            .on_action(cx.listener(|this, _: &ToggleTheme, w, cx| {
                titlebar::toggle_theme(&this.state, w, cx)
            }))
            .on_action(cx.listener(|this, _: &NavigateBack, _, cx| {
                this.state.update(cx, |s, cx| s.navigate_back(cx))
            }))
            .on_action(cx.listener(|this, _: &NavigateForward, _, cx| {
                this.state.update(cx, |s, cx| s.navigate_forward(cx))
            }))
            .on_action(cx.listener(|this, _: &QuitApp, w, cx| {
                close_guard::handle_explicit_quit(&this.state, w, cx)
            }))
            .child(titlebar::render_titlebar(&self.state, window, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_hidden()
                    // Heavy inactive view is unmounted/not rendered per AGENTS.md.
                    .child(match mode {
                        WorkbenchWindowMode::Agent => self.agent_view.clone().into_any_element(),
                        WorkbenchWindowMode::Editor => self.editor_view.clone().into_any_element(),
                    }),
            )
            .when(show_overlay_layer, |this| {
                this.child(div().absolute().inset_0().child(self.overlay_host.clone()))
            })
    }
}

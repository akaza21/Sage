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
use crate::state::{ActiveOverlay, WorkbenchState};
use crate::terminal::TerminalDock;
use crate::theme::UI_FONT_FAMILY;

pub use self::chat_search::{ChatSearchHitRow, search_chats_full_text};
pub use self::chat_search_text::{
    clean_search_snippet_markdown, find_case_insensitive_match_ranges,
};
pub use self::commands::{
    COMMANDS, CommandId, CommandSpec, filter_commands, filter_commands_for_mode,
};
use self::keybindings::WORKBENCH_KEY_CONTEXT;
pub(crate) use self::keybindings::platform_chord;
pub use self::keybindings::{
    CloseEditorTab, DismissOverlay, FindInChat, NavigateBack, NavigateForward, NewChat,
    OpenChatSearch, OpenCommandPalette, OpenQuickOpen, OpenSettings, QuitApp, SwitchToAgentMode,
    SwitchToEditorMode, ToggleOverview, ToggleRightPane, ToggleSidebar, ToggleTerminal,
    ToggleTheme, ToggleWindowMode, register_keybindings,
};
use self::overlays::OverlayHost;
pub(crate) use self::overview::render_overview_popover;
pub use self::overview_tasks::{format_overview_tasks_pill, overview_files_surface_action};
use self::shell_sig::ShellRenderSig;
pub use self::titlebar_parts::display_chat_title;
pub use crate::browser::keys::{
    BrowserCloseTab, BrowserFindInPage, BrowserFocusAddressBar, BrowserNewTab,
};

use self::workbench_actions::{FocusTransition, focus_tracks_terminal_open};

pub struct WorkbenchView {
    pub(super) state: Entity<WorkbenchState>,
    pub(super) agent_view: Entity<AgentView>,
    editor_view: Entity<EditorView>,
    pub(super) terminal_dock: Entity<TerminalDock>,
    overlay_host: Entity<OverlayHost>,
    pub(super) focus_handle: FocusHandle,
    pub(super) saved_focus: Option<FocusHandle>,
    pub(super) was_terminal_open: bool,
    pub(super) was_chat_find_open: bool,
    pub(super) was_lightbox_open: bool,
    pub(super) last_overlay: Option<ActiveOverlay>,
    last_overview_chat_id: Option<String>,
    last_overview_proj_rev: u64,
    last_active_project_id: Option<String>,
    pub(super) last_composer_focus_seq: u64,
    pub(super) last_mode: WorkbenchWindowMode,
    last_shell_sig: ShellRenderSig,
    last_tray_turn_sig: (u64, u64, usize),
    last_tray_active_turns: usize,
    pub(super) last_window_placement: Option<sage_workbench_store::WindowPlacement>,
    pub(super) pending_window_placement: Option<sage_workbench_store::WindowPlacement>,
    pub(super) window_placement_save_task: Option<gpui::Task<()>>,
    _subscriptions: Vec<Subscription>,
}

/// Dismisses floating popovers on window deactivation and closes the image/diagram lightbox
/// unless a Sage-owned native dialog (such as a PNG/SVG save prompt) caused the blur (`T3`).
pub fn handle_window_blur(state: &Entity<WorkbenchState>, cx: &mut gpui::App) {
    crate::popover::PopoverDismissRegistry::dismiss_all(cx);
    if crate::native_dialog::active_native_dialog_count() == 0 {
        state.update(cx, |s, cx| {
            let _ = s.close_lightbox(cx);
        });
    }
}

impl WorkbenchView {
    pub fn new(state: Entity<WorkbenchState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let initial = state.read(cx);
        let was_terminal_open = focus_tracks_terminal_open(initial);
        let was_chat_find_open = initial.chat_find_open;
        let was_lightbox_open = initial.lightbox.is_some();
        let last_overlay = initial.overlay;
        let last_active_project_id = initial.active_project.as_ref().map(|p| p.id.clone());
        let last_composer_focus_seq = initial.composer_focus_seq;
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
        let blur_state = state.clone();
        let activation_sub = cx.observe_window_activation(window, move |_, window, cx| {
            let active = window.is_window_active();
            sage_acp_core::visibility::set_window_minimized(!active);
            if !active {
                handle_window_blur(&blur_state, cx);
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
                composer_focus_seq,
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
                    snap.composer_focus_seq,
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

            if overlay == Some(ActiveOverlay::Overview)
                && (this.last_overlay != Some(ActiveOverlay::Overview)
                    || this.last_overview_chat_id != overview_chat
                    || this.last_overview_proj_rev != proj_rev)
            {
                overview_actions::refresh_overview_terminals(&state, cx);
                state.update(cx, |s, cx| s.refresh_active_repositories_if_needed(cx));
                this.last_overview_proj_rev = proj_rev;
            }
            this.sync_focus_transitions(
                FocusTransition {
                    overlay,
                    terminal_open,
                    chat_find_open,
                    lightbox_open,
                    mode,
                    composer_focus_seq,
                },
                window,
                cx,
            );
            this.last_overview_chat_id = overview_chat;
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
        let root_fh = focus_handle.clone();
        let profile_dir_for_cleanup = state.read(cx).runtime.profile_dir().to_path_buf();
        state.update(cx, |s, cx| {
            s.root_focus_handle = Some(root_fh);
            s.refresh_active_repositories_if_needed(cx);
        });
        cx.spawn(async move |this, cx| {
            let removed = cx
                .background_executor()
                .spawn(async move {
                    crate::browser::cleanup_legacy_sibling_browser_profile(&profile_dir_for_cleanup)
                })
                .await;
            if removed {
                let _ = this.update(cx, |view, cx| {
                    view.state.update(cx, |s, cx| {
                        s.push_toast(crate::browser::LEGACY_PROFILE_RESET_TOAST, false);
                        cx.notify();
                    });
                });
            }
        })
        .detach();
        let quit_persist_sub = cx.on_app_quit(|this, cx| {
            this.state
                .update(cx, |s, _| s.flush_browser_tab_persistence());
            async {}
        });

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
            last_composer_focus_seq,
            last_mode,
            last_shell_sig,
            last_tray_turn_sig,
            last_tray_active_turns,
            last_window_placement: None,
            pending_window_placement: None,
            window_placement_save_task: None,
            _subscriptions: vec![
                activation_sub,
                bounds_sub,
                appearance_sub,
                state_sub,
                quit_persist_sub,
            ],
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
        self.ensure_fallback_focus(window, cx);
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
            .on_action(cx.listener(|this, _: &CloseEditorTab, _, cx| {
                if this.state.read(cx).window_mode == WorkbenchWindowMode::Editor {
                    this.editor_view.update(cx, |e, cx| e.close_active_tab(cx));
                }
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

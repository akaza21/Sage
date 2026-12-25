//! Root `WorkbenchView` hosting the `40px` TitleBar, active Surface, Agent, or Editor view
//! on the `#09090A` Linear Charcoal tray, collapsible inset `TerminalDock`, and `OverlayHost`.
//!
//! All global shortcuts are registered as idiomatic GPUI `actions!` bound to the
//! `"Workbench"` key context so focused inputs/editors/terminals handle keys first.

pub mod chat_search;
pub mod chat_search_text;
pub mod close_guard;
mod command_list;
mod commands;
mod editor_menus;
mod keybindings;
mod keyboard_place;
mod lightbox;
mod lightbox_thumbs;
pub(crate) mod messages;
mod mode_actions;
mod notch;
mod onboarding;
mod onboarding_cards;
mod overlay_parts;
mod overlays;
mod overview;
mod overview_actions;
mod overview_git;
pub mod overview_git_model;
mod overview_git_section;
mod overview_goal;
mod overview_model;
mod overview_sections;
mod overview_tasks;
mod shell_sig;
mod shortcuts;
pub mod single_instance;
pub(crate) mod splitter;
mod titlebar;
mod titlebar_parts;
pub mod tray;
pub mod window_placement;
mod workbench_actions;

use gpui::{
    AppContext as _, Context, Entity, FocusHandle, InteractiveElement as _, IntoElement,
    MouseButton, ParentElement as _, Render, Styled as _, Subscription, Window, div,
    prelude::FluentBuilder as _,
};
use gpui_component::v_flex;
use sage_domain::chat::WorkbenchWindowMode;

use crate::agent::AgentView;
use crate::editor::EditorView;
use crate::state::{ActiveOverlay, WorkbenchState};
use crate::surface::SurfaceView;
use crate::terminal::TerminalDock;
use crate::theme::UI_FONT_FAMILY;

pub use self::chat_search::{ChatSearchHitRow, search_chats_full_text};
pub(crate) use self::chat_search_text::{MAX_LINE_BYTES, first_line};
pub use self::chat_search_text::{
    clean_search_snippet_markdown, find_case_insensitive_match_ranges,
};
pub(crate) use self::command_list::{Command, all_commands};
pub(crate) use self::commands::side_commands;
use self::editor_menus::EditorMenus;
use self::keybindings::key_context_of;
pub use self::keybindings::{
    CloneRepository, CloseEditorTab, DismissOverlay, FindInChat, GoToNewestMessage,
    GoToNextMessage, GoToPreviousMessage, MarkAllDone, NavigateBack, NavigateForward, NewChat,
    OpenChatSearch, OpenCommandPalette, OpenInbox, OpenMenuBar, OpenProjectFolder, OpenQuickOpen,
    OpenSettings, QuitApp, RediscoverHarnesses, SearchAllText, SearchInFiles, ShowMessages,
    ShowQuickAccess, ShowWelcome, SwitchToAgentMode, SwitchToEditorMode, SwitchToSurface,
    ToggleDictation, ToggleOverview, ToggleRightPane, ToggleSidebar, ToggleTerminal, ToggleTheme,
    ToggleWindowMode, register_keybindings,
};
pub(crate) use self::keybindings::{all_keys_of, keys_of, keys_text, with_keys};
use self::notch::Notch;
use self::overlays::OverlayHost;
pub(crate) use self::overview::{OVERVIEW_HEADING_H, OVERVIEW_MIN_H, OverviewPanel};
pub use self::overview_tasks::{format_overview_tasks_pill, overview_files_surface_action};
use self::shell_sig::ShellRenderSig;
pub(crate) use self::shortcuts::{ChosenKeys, choose_keys, pressed_keys, reset_keys};
pub use self::shortcuts::{command_bindings_for, load_shortcuts};
pub use self::titlebar_parts::display_chat_title;
pub use crate::browser::keys::{
    BrowserCloseTab, BrowserFindInPage, BrowserFocusAddressBar, BrowserNewTab,
};
use crate::editor::RunSideCommand;

use self::workbench_actions::{FocusTransition, focus_tracks_terminal_open, note_typed_keys};
pub use self::workbench_actions::{handle_window_blur, handle_window_focus};
use crate::popover::BoundsCell;

pub struct WorkbenchView {
    pub(super) state: Entity<WorkbenchState>,
    pub(super) agent_view: Entity<AgentView>,
    editor_view: Entity<EditorView>,
    pub(super) surface_view: Entity<SurfaceView>,
    pub(super) terminal_dock: Entity<TerminalDock>,
    overlay_host: Entity<OverlayHost>,
    pub(super) notch: Entity<Notch>,
    editor_menus: Entity<EditorMenus>,
    titlebar_buttons: BoundsCell,
    pub(super) focus_handle: FocusHandle,
    pub(super) saved_focus: Option<FocusHandle>,
    pub(super) focus_before_settings: Option<(WorkbenchWindowMode, FocusHandle)>,
    pub(super) was_settings_open: bool,
    pub(super) focus_before_terminal: Option<FocusHandle>,
    left_editor_at: Option<keyboard_place::EditorPlace>,
    pub(super) was_terminal_open: bool,
    pub(super) was_chat_find_open: bool,
    pub(super) was_lightbox_open: bool,
    pub(super) last_overlay: Option<ActiveOverlay>,
    last_overview_chat_id: Option<String>,
    last_overview_proj_rev: u64,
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

impl WorkbenchView {
    pub fn new(state: Entity<WorkbenchState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let initial = state.read(cx);
        let was_terminal_open = focus_tracks_terminal_open(initial);
        let was_chat_find_open = initial.chat_find_open;
        let was_lightbox_open = initial.lightbox.is_some();
        let (last_overlay, last_mode) = (initial.overlay, initial.window_mode);
        let was_settings_open = initial.settings_page_open();
        let last_composer_focus_seq = initial.composer_focus_seq;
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
            if active {
                handle_window_focus(&blur_state, cx);
            } else {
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
            let (focus, overview_chat, proj_rev, tray_turn_sig, next_shell_sig, popover_sig) = {
                let snap = state.read(cx);
                (
                    FocusTransition {
                        overlay: snap.overlay,
                        terminal_open: focus_tracks_terminal_open(snap),
                        chat_find_open: snap.chat_find_open,
                        lightbox_open: snap.lightbox.is_some(),
                        mode: snap.window_mode,
                        composer_focus_seq: snap.composer_focus_seq,
                        settings_open: snap.settings_page_open(),
                    },
                    (snap.window_mode == WorkbenchWindowMode::Agent)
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
            this.show_active_turns_in_tray(tray_turn_sig, cx);
            if overview_chat.is_some()
                && (this.last_overview_chat_id != overview_chat
                    || this.last_overview_proj_rev != proj_rev)
            {
                overview_actions::refresh_overview_terminals(&state, cx);
                this.last_overview_proj_rev = proj_rev;
            }
            this.sync_focus_transitions(focus, window, cx);
            this.last_overview_chat_id = overview_chat;
            if this.last_shell_sig != next_shell_sig {
                this.last_shell_sig = next_shell_sig;
                cx.notify();
            }
        });
        let keys_sub = note_typed_keys(&state, window, cx);
        let focus_sub = cx.on_focus_lost(window, Self::keep_keyboard);
        let terminal_dock = cx.new(|cx| TerminalDock::new(state.clone(), window, cx));
        let agent_view =
            cx.new(|cx| AgentView::new(state.clone(), terminal_dock.clone(), window, cx));
        let editor_view =
            cx.new(|cx| EditorView::new(state.clone(), terminal_dock.clone(), window, cx));
        let surface_view = cx.new(|cx| SurfaceView::new(state.clone(), window, cx));
        let overlay_host = cx.new(|cx| OverlayHost::new(state.clone(), window, cx));
        let editor_menus =
            cx.new(|_| EditorMenus::new(state.clone(), editor_view.clone(), terminal_dock.clone()));
        let titlebar_buttons = BoundsCell::default();
        let notch = cx.new(|cx| {
            Notch::new(
                state.clone(),
                editor_view.clone(),
                titlebar_buttons.clone(),
                window,
                cx,
            )
        });
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);
        let root_focus_sub = cx.on_focus(&focus_handle, window, Self::give_keyboard_to_editor);
        state.update(cx, |s, cx| {
            s.root_focus_handle = Some(focus_handle.clone());
            s.keep_unsent_work(cx);
        });
        crate::browser::remove_legacy_profile(&state, cx);
        let quit_persist_sub = cx.on_app_quit(|this, cx| {
            this.state.update(cx, |s, _| {
                s.send_held_answers_before_quit();
                s.flush_browser_tab_persistence();
                s.flush_editor_tabs();
            });
            async {}
        });

        Self {
            state,
            agent_view,
            editor_view,
            surface_view,
            terminal_dock,
            overlay_host,
            notch,
            editor_menus,
            titlebar_buttons,
            focus_handle,
            saved_focus: None,
            focus_before_settings: None,
            was_settings_open,
            focus_before_terminal: None,
            left_editor_at: None,
            was_terminal_open,
            was_chat_find_open,
            was_lightbox_open,
            last_overlay,
            last_overview_chat_id: None,
            last_overview_proj_rev: 0,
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
                focus_sub,
                keys_sub,
                root_focus_sub,
                state_sub,
                quit_persist_sub,
            ],
        }
    }
}

impl Render for WorkbenchView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.ensure_fallback_focus(window, cx);
        let snap = self.state.read(cx);
        let palette = snap.palette();
        let mode = snap.window_mode;
        let shows_editor_file = snap.shows_editor_file();
        let show_overlay_layer = snap.overlay.is_some()
            || snap.lightbox.is_some()
            || !snap.toasts.is_empty()
            || snap.message_list.is_open
            || snap.undo_archive.is_some()
            || snap.marked_done_count().is_some();

        v_flex()
            .size_full()
            .relative()
            .bg(palette.window)
            .text_color(palette.text_primary)
            .font_family(UI_FONT_FAMILY)
            .key_context(key_context_of(mode))
            .track_focus(&self.focus_handle)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| this.keep_keyboard(window, cx)),
            )
            .capture_any_mouse_up(|_, _, cx| {
                cx.defer(crate::popover::PopoverDismissRegistry::clear_outside_dismiss);
            })
            .on_key_down(cx.listener(Self::on_workbench_key_down))
            .on_action(cx.listener(Self::on_dismiss))
            .on_action(cx.listener(Self::on_toggle_sidebar))
            .on_action(cx.listener(Self::on_toggle_right_pane))
            .on_action(cx.listener(Self::on_toggle_mode))
            .on_action(cx.listener(|this, _: &SwitchToSurface, _, cx| {
                this.switch_mode(WorkbenchWindowMode::Surface, cx)
            }))
            .on_action(cx.listener(|this, _: &SwitchToAgentMode, _, cx| {
                this.switch_mode(WorkbenchWindowMode::Agent, cx)
            }))
            .on_action(cx.listener(|this, _: &SwitchToEditorMode, _, cx| {
                this.switch_mode(WorkbenchWindowMode::Editor, cx)
            }))
            .capture_key_up(cx.listener(Self::on_key_up))
            .on_action(cx.listener(Self::on_new_chat))
            .on_action(cx.listener(Self::on_find_in_chat))
            .on_action(cx.listener(Self::on_go_to_previous_message))
            .on_action(cx.listener(Self::on_go_to_next_message))
            .on_action(cx.listener(Self::on_go_to_newest_message))
            .on_action(cx.listener(Self::on_toggle_dictation))
            .on_action(cx.listener(|this, _: &OpenQuickOpen, _, cx| {
                this.open_overlay(ActiveOverlay::QuickOpen, cx)
            }))
            .on_action(cx.listener(Self::on_search_in_files))
            .on_action(cx.listener(|this, _: &OpenCommandPalette, _, cx| {
                this.open_overlay(ActiveOverlay::CommandPalette, cx)
            }))
            .on_action(cx.listener(|this, _: &OpenChatSearch, _, cx| {
                this.open_overlay(ActiveOverlay::ChatSearch, cx)
            }))
            .on_action(cx.listener(Self::on_search_all_text))
            .on_action(cx.listener(Self::on_show_quick_access))
            .on_action(cx.listener(Self::on_open_project_folder))
            .on_action(cx.listener(Self::on_rediscover_harnesses))
            .on_action(cx.listener(Self::on_show_messages))
            .on_action(cx.listener(Self::on_open_inbox))
            .on_action(cx.listener(Self::on_open_menu_bar))
            .on_action(cx.listener(Self::on_toggle_overview))
            .on_action(cx.listener(|this, _: &ToggleTerminal, _, cx| {
                this.state.update(cx, |s, cx| s.toggle_terminal(cx));
            }))
            .on_action(window.listener_for(&self.terminal_dock, TerminalDock::run_terminal_command))
            .on_action(window.listener_for(&self.terminal_dock, TerminalDock::run_output_command))
            .on_action(cx.listener(Self::on_open_settings))
            .on_action(cx.listener(Self::on_show_welcome))
            .on_action(cx.listener(Self::on_clone_repository))
            .on_action(cx.listener(Self::on_toggle_theme))
            .on_action(cx.listener(|this, _: &NavigateBack, _, cx| {
                this.state.update(cx, |s, cx| s.navigate_back(cx))
            }))
            .on_action(cx.listener(|this, _: &NavigateForward, _, cx| {
                this.state.update(cx, |s, cx| s.navigate_forward(cx))
            }))
            .on_action(cx.listener(Self::on_close_editor_tab))
            .on_action(cx.listener(Self::on_switch_branch))
            .when(shows_editor_file, |root| {
                root.on_action(cx.listener(Self::on_save_file))
            })
            .on_action(cx.listener(Self::on_editor_command))
            .on_action(cx.listener(|this, run: &RunSideCommand, _, cx| {
                this.state.update(cx, |s, cx| s.run_side_command(run.0, cx));
            }))
            .on_action(cx.listener(|this, _: &QuitApp, w, cx| {
                close_guard::handle_explicit_quit(&this.state, w, cx)
            }))
            .child(titlebar::render_titlebar(
                &self.state,
                &self.notch,
                &self.editor_menus,
                &self.titlebar_buttons,
                window,
                cx,
            ))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_hidden()
                    // Heavy inactive view is unmounted/not rendered per AGENTS.md.
                    .child(match mode {
                        WorkbenchWindowMode::Surface => {
                            self.surface_view.clone().into_any_element()
                        }
                        WorkbenchWindowMode::Agent => self.agent_view.clone().into_any_element(),
                        WorkbenchWindowMode::Editor => self.editor_view.clone().into_any_element(),
                    }),
            )
            .child(self.notch.clone())
            .when(show_overlay_layer, |this| {
                this.child(div().absolute().inset_0().child(self.overlay_host.clone()))
            })
    }
}

//! Root `WorkbenchView` hosting the `40px` TitleBar, active Surface, Agent, or Editor view
//! on the `#09090A` Linear Charcoal tray, collapsible inset `TerminalDock`, and `OverlayHost`.
//!
//! All global shortcuts are registered as idiomatic GPUI `actions!` bound to the
//! `"Workbench"` key context so focused inputs/editors/terminals handle keys first.

mod agent_sign_in_dialog;
mod chat_search;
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
mod overlay_parts;
mod overlays;
mod overview;
mod overview_actions;
mod overview_git;
pub mod overview_git_model;
mod overview_git_section;
mod overview_goal;
mod overview_model;
mod overview_parts;
mod overview_pr_card;
mod overview_sections;
mod overview_tasks;
mod remote_folder_picker;
mod shell_sig;
mod shortcuts;
mod sign_in_dialog;
pub mod single_instance;
pub(crate) mod splitter;
mod titlebar;
mod titlebar_parts;
pub mod tray;
mod undo_notice;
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
use crate::editor::{EditorView, RunSideCommand};
use crate::state::{WorkbenchState, prompt_add_project_root, prompt_open_project_folder};
use crate::surface::SurfaceView;
use crate::terminal::TerminalDock;
use crate::theme::UI_FONT_FAMILY;

pub(crate) use self::chat_search_text::{MAX_LINE_BYTES, first_line};
pub use self::chat_search_text::{
    clean_search_snippet_markdown, find_case_insensitive_match_ranges, without_line_markdown,
};
pub(crate) use self::command_list::{Command, all_commands};
pub(crate) use self::commands::side_commands;
use self::commands::{STATE_COMMANDS, toggle_theme};
use self::editor_menus::EditorMenus;
use self::keybindings::key_context_of;
pub use self::keybindings::{
    AddFolderToProject, CloneRepository, CloseEditorTab, DismissOverlay, FindInChat, MarkAllDone,
    NavigateBack, NavigateForward, NewChat, OpenChatSearch, OpenCommandPalette, OpenInbox,
    OpenMenuBar, OpenProjectFolder, OpenQuickOpen, OpenSettings, QuitApp, RediscoverHarnesses,
    SearchAllText, SearchInFiles, ShowMessages, ShowQuickAccess, ShowWelcome, SwitchToAgentMode,
    SwitchToEditorMode, SwitchToSurface, ToggleDictation, ToggleOverview, ToggleRightPane,
    ToggleSidebar, ToggleTerminal, ToggleTheme, ToggleWindowMode, register_keybindings,
};
pub(crate) use self::keybindings::{all_keys_of, keys_of, keys_text, with_keys};
use self::notch::Notch;
use self::overlays::OverlayHost;
pub(crate) use self::overview::{OVERVIEW_HEADING_H, OVERVIEW_MIN_H, OverviewPanel};
use self::shell_sig::ShellRenderSig;
pub(crate) use self::shortcuts::{ChosenKeys, choose_keys, pressed_keys, reset_keys};
pub use self::shortcuts::{command_bindings_for, load_shortcuts};
pub(crate) use self::titlebar_parts::named_by_text;
pub use crate::browser::keys::{
    BrowserCloseTab, BrowserFindInPage, BrowserFocusAddressBar, BrowserNewTab,
};
pub use sage_domain::chat::display_chat_title;

use self::workbench_actions::{FocusTransition, note_typed_keys};
pub use self::workbench_actions::{handle_window_blur, handle_window_focus};
use crate::popover::BoundsCell;

pub const EDITOR_SLEEP_DELAY: std::time::Duration = std::time::Duration::from_secs(30);

pub struct WorkbenchView {
    pub(super) state: Entity<WorkbenchState>,
    pub(super) agent_view: Entity<AgentView>,
    editor_view: Entity<EditorView>,
    pub(super) surface_view: Entity<SurfaceView>,
    pub(super) terminal_dock: Entity<TerminalDock>,
    overlay_host: Entity<OverlayHost>,
    pub(super) notch: Entity<Notch>,
    editor_menus: Entity<EditorMenus>,
    titlebar_buttons: (BoundsCell, BoundsCell),
    pub(super) focus_handle: FocusHandle,
    pub(super) saved_focus: Option<FocusHandle>,
    pub(super) focus_before_settings: Option<(WorkbenchWindowMode, FocusHandle)>,
    pub(super) focus_before_terminal: Option<FocusHandle>,
    left_at: Vec<keyboard_place::LeftPlace>,
    last_focus: FocusTransition,
    last_overview_chat_id: Option<String>,
    last_overview_proj_rev: u64,
    last_shell_sig: ShellRenderSig,
    last_window_mode: WorkbenchWindowMode,
    editor_sleep_task: Option<gpui::Task<()>>,
    last_tray_turn_sig: (u64, u64, usize),
    last_tray_active_turns: usize,
    pub(super) last_window_placement: Option<sage_workbench_store::WindowPlacement>,
    pub(super) window_placement_save_task: Option<gpui::Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl WorkbenchView {
    pub fn new(state: Entity<WorkbenchState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let initial = state.read(cx);
        let last_focus = FocusTransition::capture(initial);
        let last_shell_sig = ShellRenderSig::capture(initial);
        let last_window_mode = initial.window_mode;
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
            (if active {
                handle_window_focus
            } else {
                handle_window_blur
            })(&blur_state, cx);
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
        let state_sub =
            cx.observe_in(&state, window, |this, state, window, cx| {
                let (
                    focus,
                    overview_chat,
                    proj_rev,
                    tray_turn_sig,
                    next_shell_sig,
                    popover_sig,
                    mode,
                ) = {
                    let snap = state.read(cx);
                    (
                        FocusTransition::capture(snap),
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
                        snap.window_mode,
                    )
                };
                if this.last_window_mode != mode {
                    if mode == WorkbenchWindowMode::Editor {
                        this.editor_sleep_task = None;
                    } else if this.last_window_mode == WorkbenchWindowMode::Editor {
                        this.editor_sleep_task = Some(cx.spawn(async move |this, cx| {
                            cx.background_executor().timer(EDITOR_SLEEP_DELAY).await;
                            let _ = this.update(cx, |shell, cx| {
                                shell.editor_sleep_task = None;
                                if shell.state.read(cx).window_mode != WorkbenchWindowMode::Editor {
                                    shell
                                        .editor_view
                                        .update(cx, |e, cx| e.sleep_clean_views(cx));
                                }
                            });
                        }));
                    }
                    this.last_window_mode = mode;
                }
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
        let focus_sub = cx.on_focus_lost(window, Self::replace_lost_place);
        let terminal_dock = cx.new(|cx| TerminalDock::new(state.clone(), window, cx));
        let agent_view =
            cx.new(|cx| AgentView::new(state.clone(), terminal_dock.clone(), window, cx));
        let editor_view =
            cx.new(|cx| EditorView::new(state.clone(), terminal_dock.clone(), window, cx));
        let surface_view = cx.new(|cx| SurfaceView::new(state.clone(), window, cx));
        let overlay_host = cx.new(|cx| OverlayHost::new(state.clone(), window, cx));
        let editor_menus =
            cx.new(|_| EditorMenus::new(state.clone(), editor_view.clone(), terminal_dock.clone()));
        let titlebar_buttons = (BoundsCell::default(), BoundsCell::default());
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
        Self::give_first_keyboard(&focus_handle, window, cx);
        let root_focus_sub = cx.on_focus(&focus_handle, window, Self::give_keyboard_to_editor);
        state.update(cx, |s, cx| {
            s.root_focus_handle = Some(focus_handle.clone());
            s.keep_unsent_work(cx);
            s.refresh_open_requests(cx);
        });
        crate::browser::remove_legacy_profile(&state, cx);
        let quit_persist_sub = cx.on_app_quit(|this, cx| {
            let unfinished = this.state.update(cx, |s, _| {
                s.send_held_answers_before_quit();
                s.flush_browser_tab_persistence();
                s.flush_editor_tabs();
                s.keep_unfinished_texts()
            });
            async move {
                for work in unfinished {
                    let _ = work.await;
                }
            }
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
            focus_before_terminal: None,
            left_at: Vec::new(),
            last_focus,
            last_overview_chat_id: None,
            last_overview_proj_rev: 0,
            last_shell_sig,
            last_window_mode,
            editor_sleep_task: None,
            last_tray_turn_sig,
            last_tray_active_turns,
            last_window_placement: None,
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

    pub fn editor_view(&self) -> &Entity<EditorView> {
        &self.editor_view
    }
}

impl Render for WorkbenchView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.ensure_fallback_focus(window, cx);
        let snap = self.state.read(cx);
        let palette = snap.palette();
        let mode = snap.window_mode;
        let shows_editor_file = snap.shows_editor_file();
        let show_overlay_layer = snap.is_covered()
            || !snap.toasts.is_empty()
            || snap.message_list.is_open
            || snap.undo_archive.is_some()
            || !snap.marked_done().is_empty();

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
            .on_any_mouse_down(cx.listener(|this, ev: &gpui::MouseDownEvent, _, cx| {
                if commands::handle_navigate_mouse_button(&this.state, ev.button, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_any_mouse_down(
                window.listener_for(&self.overlay_host, OverlayHost::end_typing_elsewhere),
            )
            .capture_any_mouse_up(|_, _, cx| {
                cx.defer(crate::popover::PopoverDismissRegistry::clear_outside_dismiss);
            })
            .on_key_down(cx.listener(Self::on_workbench_key_down))
            .on_action(cx.listener(Self::on_dismiss))
            .capture_key_up(cx.listener(Self::on_key_up))
            .on_action(cx.listener(Self::on_go_to_message))
            .on_action(cx.listener(Self::on_toggle_dictation))
            .on_action(cx.listener(Self::on_search_in_files))
            .on_action(cx.listener(|this, _: &OpenProjectFolder, _, cx| {
                prompt_open_project_folder(this.state.clone(), cx);
            }))
            .on_action(cx.listener(|this, _: &AddFolderToProject, _, cx| {
                prompt_add_project_root(this.state.clone(), cx);
            }))
            .on_action(cx.listener(Self::on_open_inbox))
            .on_action(cx.listener(Self::on_open_menu_bar))
            .on_action(window.listener_for(&self.terminal_dock, TerminalDock::run_terminal_command))
            .on_action(window.listener_for(&self.terminal_dock, TerminalDock::run_output_command))
            .on_action(window.listener_for(&self.state, toggle_theme))
            .on_action(cx.listener(Self::on_close_editor_tab))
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
            .map(|root| {
                STATE_COMMANDS.iter().fold(root, |root, (action, change)| {
                    let state = self.state.clone();
                    root.on_boxed_action(*action, move |_, _, cx| {
                        state.update(cx, |state, cx| {
                            if state
                                .overlay
                                .is_none_or(crate::state::ActiveOverlay::is_in_notch)
                            {
                                change(state, cx);
                            }
                        });
                    })
                })
            })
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

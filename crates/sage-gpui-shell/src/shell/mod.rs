//! Root `WorkbenchView` hosting the `40px` TitleBar, active Surface, Agent, or Editor view
//! on the `#09090A` Linear Charcoal tray, collapsible inset `TerminalDock`, and `OverlayHost`.
//!
//! All global shortcuts are registered as idiomatic GPUI `actions!` bound to the
//! `"Workbench"` key context so focused inputs/editors/terminals handle keys first.

mod agent_sign_in_dialog;
mod chat_search;
mod commands;
mod editor_menus;
mod keyboard_place;
mod lightbox;
mod lightbox_thumbs;
pub(crate) mod messages;
mod mode_actions;
mod notch;
mod overlay_parts;
mod overlays;
mod remote_folder_picker;
mod shell_sig;
mod sign_in_dialog;
mod undo_notice;
mod walkthrough;
mod workbench_actions;
mod workbench_slots;

pub(crate) use sage_gpui_chat::{overview_actions, overview_parts};

use sage_gpui_core::shell_shared::shortcuts;
pub use sage_gpui_core::shell_shared::{
    chat_search_text, close_guard, overview_git_model, single_instance, tray, window_placement,
};
pub(crate) use sage_gpui_core::shell_shared::{command_list, keybindings};

use gpui::{
    AppContext as _, Context, Entity, FocusHandle, InteractiveElement as _, IntoElement,
    MouseButton, ParentElement as _, Render, Styled as _, Subscription, Window, div,
    prelude::FluentBuilder as _,
};
use gpui_component::v_flex;
use sage_domain::chat::WorkbenchWindowMode;

use crate::surface::SurfaceView;
use sage_gpui_chat::agent::{AgentView, ChatPane, ChatSlot};
use sage_gpui_core::state::{WorkbenchState, prompt_add_project_root, prompt_open_project_folder};
use sage_gpui_core::terminal::TerminalDock;
use sage_gpui_core::theme::UI_FONT_FAMILY;
use sage_gpui_core::titlebar_slot::{TitlebarRenderer, noop_titlebar_renderer};
use sage_gpui_editor::editor::{EditorView, RunSideCommand};

pub(crate) use self::chat_search_text::first_line;
pub use self::chat_search_text::{
    clean_search_snippet_markdown, find_case_insensitive_match_ranges, without_line_markdown,
};
pub(crate) use self::command_list::{Command, all_commands};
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
use self::shell_sig::ShellRenderSig;
pub(crate) use self::shortcuts::{ChosenKeys, choose_keys, pressed_keys, reset_keys};
pub use self::shortcuts::{command_bindings_for, load_shortcuts};
pub use sage_domain::chat::display_chat_title;
pub use sage_gpui_core::browser::keys::{
    BrowserCloseTab, BrowserFindInPage, BrowserFocusAddressBar, BrowserNewTab,
};
pub use sage_gpui_core::walkthrough::StartQuickTour;

use self::workbench_actions::{FocusTransition, note_typed_keys};
pub use self::workbench_actions::{handle_window_blur, handle_window_focus};
use self::workbench_slots::editor_view_slots;
use sage_gpui_core::popover::BoundsCell;

pub const EDITOR_SLEEP_DELAY: std::time::Duration = std::time::Duration::from_secs(30);

pub struct WorkbenchView {
    pub(super) state: Entity<WorkbenchState>,
    pub(super) agent_view: Entity<AgentView>,
    pub(super) editor_chat: Entity<ChatPane>,
    pub(super) editor_view: Entity<EditorView>,
    pub(super) surface_view: Entity<SurfaceView>,
    pub(super) terminal_dock: Entity<TerminalDock>,
    overlay_host: Entity<OverlayHost>,
    pub(super) notch: Entity<Notch>,
    editor_menus: Entity<EditorMenus>,
    pub(super) titlebar_buttons: (BoundsCell, BoundsCell),
    render_titlebar: TitlebarRenderer,
    pub(super) focus_handle: FocusHandle,
    pub(super) saved_focus: Option<FocusHandle>,
    pub(super) focus_before_settings: Option<(WorkbenchWindowMode, FocusHandle)>,
    pub(super) focus_before_terminal: Option<FocusHandle>,
    left_at: Vec<keyboard_place::LeftPlace>,
    last_focus: FocusTransition,
    pub(super) last_overview_chat_id: Option<String>,
    pub(super) last_overview_proj_rev: u64,
    last_shell_sig: ShellRenderSig,
    pub(super) last_window_mode: WorkbenchWindowMode,
    pub(super) editor_sleep_task: Option<gpui::Task<()>>,
    last_tray_turn_sig: (u64, u64, usize),
    last_tray_active_turns: usize,
    pub(super) last_window_placement: Option<sage_workbench_store::WindowPlacement>,
    pub(super) window_placement_save_task: Option<gpui::Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl WorkbenchView {
    pub fn new(state: Entity<WorkbenchState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::new_with_titlebar(state, noop_titlebar_renderer(), window, cx)
    }

    pub fn new_with_titlebar(
        state: Entity<WorkbenchState>,
        render_titlebar: TitlebarRenderer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial = state.read(cx);
        let last_focus = FocusTransition::capture(initial);
        let last_shell_sig = ShellRenderSig::capture(initial);
        let last_window_mode = initial.window_mode;
        let initial_popover_sig = sage_gpui_core::popover::PopoverContextSig::capture(initial);
        let last_tray_turn_sig = (
            initial.projection_revision,
            initial.rail_revision,
            initial.pending_send_turns.len(),
        );
        let last_tray_active_turns = initial.active_turn_count();
        sage_gpui_core::popover::PopoverDismissRegistry::sync_context(initial_popover_sig, cx);
        sage_gpui_core::walkthrough::init_walkthrough_anchors(cx);
        crate::settings::register_quick_tour_replay(
            cx,
            sage_gpui_core::walkthrough::dispatch_start_quick_tour,
        );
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
            workbench_slots::schedule_debounced_window_placement(this, window, cx);
        });
        let appearance_sub = cx.observe_window_appearance(window, |this, window, cx| {
            sage_gpui_core::theme::sync_system_appearance(window);
            let s = this.state.read(cx);
            if s.theme == sage_workbench_store::UiTheme::System {
                let (theme, preset) = (s.theme, s.dark_preset);
                sage_gpui_core::theme::apply_sage_theme_preset(theme, preset, Some(window), cx);
                cx.notify();
            }
        });
        let state_sub = cx.observe_in(&state, window, Self::on_state_observed);
        let keys_sub = note_typed_keys(&state, window, cx);
        let focus_sub = cx.on_focus_lost(window, Self::replace_lost_place);
        let terminal_dock = cx.new(|cx| TerminalDock::new(state.clone(), window, cx));
        let agent_view =
            cx.new(|cx| AgentView::new(state.clone(), terminal_dock.clone(), window, cx));
        let editor_chat = cx.new(|cx| ChatPane::new(state.clone(), ChatSlot::Editor, window, cx));
        let editor_slots = editor_view_slots(&editor_chat);
        let editor_view = cx.new(|cx| {
            EditorView::new_with_slots(
                state.clone(),
                terminal_dock.clone(),
                editor_slots,
                window,
                cx,
            )
        });
        let surface_view = cx.new(|cx| SurfaceView::new(state.clone(), window, cx));
        let overlay_host = cx.new(|cx| OverlayHost::new(state.clone(), window, cx));
        let overlay_sub = cx.observe(&overlay_host, |_, _, cx| cx.notify());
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
        sage_gpui_core::browser::remove_legacy_profile(&state, cx);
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
            editor_chat,
            editor_view,
            surface_view,
            terminal_dock,
            overlay_host,
            notch,
            editor_menus,
            titlebar_buttons,
            render_titlebar,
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
                overlay_sub,
                root_focus_sub,
                state_sub,
                quit_persist_sub,
            ],
        }
    }

    pub fn editor_view(&self) -> &Entity<EditorView> {
        &self.editor_view
    }

    pub fn active_walkthrough(
        &self,
        cx: &gpui::App,
    ) -> Option<sage_gpui_core::walkthrough::ActiveWalkthrough> {
        self.overlay_host.read(cx).active_walkthrough()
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
            || !snap.marked_done().is_empty()
            || self.overlay_host.read(cx).has_active_walkthrough();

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
                cx.defer(sage_gpui_core::popover::PopoverDismissRegistry::clear_outside_dismiss);
            })
            .on_key_down(cx.listener(Self::on_workbench_key_down))
            .on_action(cx.listener(|this, action: &DismissOverlay, window, cx| {
                if !this
                    .overlay_host
                    .update(cx, |host, cx| host.dismiss_walkthrough(window, cx))
                {
                    this.on_dismiss(action, window, cx);
                }
            }))
            .on_action(cx.listener(Self::on_start_quick_tour))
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
                                .is_none_or(sage_gpui_core::state::ActiveOverlay::is_in_notch)
                            {
                                change(state, cx);
                            }
                        });
                    })
                })
            })
            .child((self.render_titlebar)(
                self.titlebar_slots(window, cx),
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

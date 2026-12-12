//! Root `WorkbenchView` hosting the `40px` TitleBar, active Agent or Editor view
//! on the `#161615` matte tray, collapsible inset `TerminalDock`, and `OverlayHost`.
//!
//! All global shortcuts are registered as idiomatic GPUI `actions!` bound to the
//! `"Workbench"` key context so focused inputs/editors/terminals handle keys first.

mod commands;
mod overlay_parts;
mod overlays;
mod overview;
mod overview_sections;
mod quick_open;
pub(crate) mod splitter;
mod titlebar;
mod titlebar_parts;

use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, InteractiveElement as _, IntoElement,
    KeyBinding, MouseButton, ParentElement as _, Render, Styled as _, Subscription, Window,
    actions, div, prelude::FluentBuilder as _, px,
};
use gpui_component::v_flex;
use sage_domain::chat::WorkbenchWindowMode;

use crate::agent::AgentView;
use crate::editor::EditorView;
use crate::state::{ActiveOverlay, WorkbenchState};
use crate::terminal::TerminalDock;
use crate::theme::{SagePalette, UI_FONT_FAMILY};

use self::overlays::OverlayHost;

const TERMINAL_DOCK_HEIGHT: f32 = 240.0;
const WORKBENCH_KEY_CONTEXT: &str = "Workbench";

actions!(
    sage_workbench,
    [
        DismissOverlay,
        ToggleSidebar,
        ToggleWindowMode,
        SwitchToAgentMode,
        SwitchToEditorMode,
        NewChat,
        FindInChat,
        OpenQuickOpen,
        OpenCommandPalette,
        OpenChatSearch,
        ToggleOverview,
        ToggleTerminal,
        OpenSettings,
        ToggleTheme,
        NavigateBack,
        NavigateForward,
    ]
);

/// Picks the macOS (`cmd-`) or Windows/Linux (`ctrl-`) static keystroke literal
/// (`gpui::KeyBinding::new` parses without an OS argument, so `"secondary-"` is rejected).
pub(crate) const fn platform_chord(mac: &'static str, other: &'static str) -> &'static str {
    if cfg!(target_os = "macos") {
        mac
    } else {
        other
    }
}

/// Registers all top-level workbench shortcuts scoped to the `"Workbench"` key context.
pub fn register_keybindings(cx: &mut App) {
    let ctx = Some(WORKBENCH_KEY_CONTEXT);
    cx.bind_keys([
        KeyBinding::new("escape", DismissOverlay, ctx),
        KeyBinding::new(platform_chord("cmd-b", "ctrl-b"), ToggleSidebar, ctx),
        KeyBinding::new(
            platform_chord("cmd-shift-e", "ctrl-shift-e"),
            ToggleWindowMode,
            ctx,
        ),
        KeyBinding::new(platform_chord("cmd-1", "ctrl-1"), SwitchToAgentMode, ctx),
        KeyBinding::new(platform_chord("cmd-2", "ctrl-2"), SwitchToEditorMode, ctx),
        KeyBinding::new(platform_chord("cmd-n", "ctrl-n"), NewChat, ctx),
        KeyBinding::new(platform_chord("cmd-f", "ctrl-f"), FindInChat, ctx),
        KeyBinding::new(platform_chord("cmd-p", "ctrl-p"), OpenQuickOpen, ctx),
        KeyBinding::new(
            platform_chord("cmd-shift-p", "ctrl-shift-p"),
            OpenCommandPalette,
            ctx,
        ),
        KeyBinding::new(platform_chord("cmd-k", "ctrl-k"), OpenChatSearch, ctx),
        KeyBinding::new(
            platform_chord("cmd-alt-o", "ctrl-alt-o"),
            ToggleOverview,
            ctx,
        ),
        KeyBinding::new(platform_chord("cmd-`", "ctrl-`"), ToggleTerminal, ctx),
        KeyBinding::new(platform_chord("cmd-j", "ctrl-j"), ToggleTerminal, ctx),
        KeyBinding::new(platform_chord("cmd-,", "ctrl-,"), OpenSettings, ctx),
        KeyBinding::new(
            platform_chord("cmd-shift-l", "ctrl-shift-l"),
            ToggleTheme,
            ctx,
        ),
        KeyBinding::new(platform_chord("cmd-[", "alt-left"), NavigateBack, ctx),
        KeyBinding::new(platform_chord("cmd-]", "alt-right"), NavigateForward, ctx),
    ]);
}

pub struct WorkbenchView {
    state: Entity<WorkbenchState>,
    agent_view: Entity<AgentView>,
    editor_view: Entity<EditorView>,
    terminal_dock: Entity<TerminalDock>,
    overlay_host: Entity<OverlayHost>,
    focus_handle: FocusHandle,
    saved_focus: Option<FocusHandle>,
    was_terminal_open: bool,
    was_chat_find_open: bool,
    last_overlay: Option<ActiveOverlay>,
    last_mode: WorkbenchWindowMode,
    _subscriptions: Vec<Subscription>,
}

impl WorkbenchView {
    pub fn new(state: Entity<WorkbenchState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let initial = state.read(cx);
        let was_terminal_open = initial.terminal_open;
        let was_chat_find_open = initial.chat_find_open;
        let last_overlay = initial.overlay;
        let last_mode = initial.window_mode;
        let state_sub = cx.observe_in(&state, window, |this, state, window, cx| {
            let snap = state.read(cx);
            let overlay = snap.overlay;
            let terminal_open = snap.terminal_open;
            let chat_find_open = snap.chat_find_open;
            let mode = snap.window_mode;

            let mode_changed = this.last_mode != mode;
            let terminal_closed = this.was_terminal_open && !terminal_open;
            let find_closed = this.was_chat_find_open && !chat_find_open;
            let overlay_opened = this.last_overlay.is_none() && overlay.is_some();
            let overlay_closed = this.last_overlay.is_some() && overlay.is_none();
            let overlay_swapped =
                this.last_overlay.is_some() && overlay.is_some() && this.last_overlay != overlay;
            let non_input_overlay = matches!(
                overlay,
                Some(ActiveOverlay::SettingsModal | ActiveOverlay::Overview)
            );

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
            this.last_overlay = overlay;
            this.last_mode = mode;
            cx.notify();
        });
        let agent_view = cx.new(|cx| AgentView::new(state.clone(), window, cx));
        let editor_view = cx.new(|cx| EditorView::new(state.clone(), window, cx));
        let terminal_dock = cx.new(|cx| TerminalDock::new(state.clone(), window, cx));
        let overlay_host = cx.new(|cx| OverlayHost::new(state.clone(), window, cx));
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);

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
            last_overlay,
            last_mode,
            _subscriptions: vec![state_sub],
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

    fn on_dismiss(&mut self, _: &DismissOverlay, _window: &mut Window, cx: &mut Context<Self>) {
        let closed = self.state.update(cx, |s, cx| {
            if s.overlay.is_some() {
                s.overlay = None;
                cx.notify();
                true
            } else if s.chat_find_open {
                s.chat_find_open = false;
                cx.notify();
                true
            } else {
                false
            }
        });
        if !closed {
            cx.propagate();
        }
    }

    fn on_toggle_sidebar(&mut self, _: &ToggleSidebar, _: &mut Window, cx: &mut Context<Self>) {
        self.state.update(cx, |s, cx| {
            s.sidebar_collapsed = !s.sidebar_collapsed;
            cx.notify();
        });
    }

    fn on_toggle_mode(&mut self, _: &ToggleWindowMode, _: &mut Window, cx: &mut Context<Self>) {
        self.state.update(cx, |s, cx| {
            let next = match s.window_mode {
                WorkbenchWindowMode::Agent => WorkbenchWindowMode::Editor,
                WorkbenchWindowMode::Editor => WorkbenchWindowMode::Agent,
            };
            s.set_window_mode(next, cx);
        });
    }

    fn on_new_chat(&mut self, _: &NewChat, _: &mut Window, cx: &mut Context<Self>) {
        self.state.update(cx, |s, cx| {
            s.create_chat_in_active_project(cx);
        });
    }

    fn on_find_in_chat(&mut self, _: &FindInChat, _: &mut Window, cx: &mut Context<Self>) {
        let handled = self.state.update(cx, |s, cx| {
            if s.window_mode == WorkbenchWindowMode::Agent {
                s.chat_find_open = !s.chat_find_open;
                cx.notify();
                true
            } else {
                false
            }
        });
        if !handled {
            cx.propagate();
        }
    }

    fn open_overlay(&mut self, target: ActiveOverlay, cx: &mut Context<Self>) {
        self.state.update(cx, |s, cx| {
            s.overlay = Some(target);
            cx.notify();
        });
    }
}

impl Render for WorkbenchView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let snap = self.state.read(cx);
        let palette = SagePalette::for_ui_theme(snap.theme);
        let mode = snap.window_mode;
        let terminal_open = snap.terminal_open;
        let show_overlay_layer = snap.overlay.is_some() || !snap.toasts.is_empty();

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
            .on_action(cx.listener(Self::on_dismiss))
            .on_action(cx.listener(Self::on_toggle_sidebar))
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
                this.open_overlay(ActiveOverlay::QuickOpen, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenCommandPalette, _, cx| {
                this.open_overlay(ActiveOverlay::CommandPalette, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenChatSearch, _, cx| {
                this.open_overlay(ActiveOverlay::ChatSearch, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleOverview, _, cx| {
                this.state.update(cx, |s, cx| {
                    if s.overlay == Some(ActiveOverlay::Overview) {
                        s.overlay = None;
                    } else if s.window_mode == WorkbenchWindowMode::Agent {
                        s.overlay = Some(ActiveOverlay::Overview);
                    }
                    cx.notify();
                });
            }))
            .on_action(cx.listener(|this, _: &ToggleTerminal, _, cx| {
                this.state.update(cx, |s, cx| {
                    s.terminal_open = !s.terminal_open;
                    cx.notify();
                });
            }))
            .on_action(cx.listener(|this, _: &OpenSettings, _, cx| {
                this.state.update(cx, |s, cx| s.open_settings(cx));
            }))
            .on_action(cx.listener(|this, _: &ToggleTheme, window, cx| {
                titlebar::toggle_theme(&this.state, window, cx);
            }))
            .on_action(cx.listener(|this, _: &NavigateBack, _, cx| {
                this.state.update(cx, |s, cx| s.navigate_back(cx));
            }))
            .on_action(cx.listener(|this, _: &NavigateForward, _, cx| {
                this.state.update(cx, |s, cx| s.navigate_forward(cx));
            }))
            .child(titlebar::render_titlebar(&self.state, cx))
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
            .when(terminal_open, |this| {
                this.child(
                    div()
                        .h(px(TERMINAL_DOCK_HEIGHT))
                        .w_full()
                        .flex_shrink_0()
                        .px(px(8.0))
                        .pb(px(8.0))
                        .child(
                            div()
                                .size_full()
                                .rounded(px(10.0))
                                .bg(palette.card)
                                .border_1()
                                .border_color(palette.hairline)
                                .overflow_hidden()
                                .child(self.terminal_dock.clone()),
                        ),
                )
            })
            .when(show_overlay_layer, |this| {
                this.child(div().absolute().inset_0().child(self.overlay_host.clone()))
            })
    }
}

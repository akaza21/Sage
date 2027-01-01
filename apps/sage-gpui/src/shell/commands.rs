use std::any::Any;

use gpui::{Action, App, Context, Entity, FocusHandle, MouseButton, NavigationDirection, Window};
use sage_domain::chat::WorkbenchWindowMode::{Agent, Editor, Surface};
use sage_workbench_store::{
    DEFAULT_UI_ZOOM_PCT, MAX_UI_ZOOM_PCT, MIN_UI_ZOOM_PCT, UiTheme, step_ui_zoom_pct,
};

use super::WorkbenchView;
use super::command_list::{Command, all_commands, is_text_action};
use super::keybindings::*;
use crate::agent::GoToMessage;
use crate::editor::{EditorCommand, EditorView, RunSideCommand, SwitchBranch};
use crate::state::{ActiveOverlay, SideCommand, WorkbenchState};
use crate::theme::{active_ui_zoom_pct, apply_sage_theme_preset, sync_appearance_tokens};

pub(super) struct CommandPlaces {
    pub(super) field_in_use: Option<FocusHandle>,
    pub(super) open_file: Option<FocusHandle>,
    pub(super) window: FocusHandle,
}

impl CommandPlaces {
    fn places_of(
        &self,
        action: &dyn Action,
        window: &Window,
    ) -> impl Iterator<Item = &FocusHandle> {
        let others = self.open_file.iter().chain([&self.window]);
        let others = others.take(if is_text_action(action) { 0 } else { 2 });
        let places = self.field_in_use.iter().chain(others);
        places.filter(|place| window.is_action_available_in(action, place))
    }

    pub(super) fn place_of(&self, action: &dyn Action, window: &Window) -> Option<&FocusHandle> {
        self.places_of(action, window).next()
    }

    pub(super) fn shortcut_of(&self, action: &dyn Action, window: &Window) -> String {
        self.places_of(action, window)
            .find_map(|place| window.highest_precedence_binding_for_action_in(action, place))
            .and_then(|binding| binding_text(&binding))
            .unwrap_or_default()
    }
}

pub(super) fn commands_for(state: &WorkbenchState) -> impl Iterator<Item = &'static Command> {
    let has_right_side = state.window_mode != Editor || state.editor_chat().is_some();
    all_commands().filter(move |command| {
        command.levels.contains(&state.window_mode)
            && (has_right_side || !ToggleRightPane.partial_eq(command.action))
            && (state.shows_composer() || !ToggleDictation.partial_eq(command.action))
            && side_of(command).is_none_or(|side| state.can_run_side_command(side))
            && editor_command(command).is_none_or(|command| command.can_run(state))
    })
}

fn side_of(command: &Command) -> Option<SideCommand> {
    let action: &dyn Any = command.action;
    Some(action.downcast_ref::<RunSideCommand>()?.0)
}

fn editor_command(command: &Command) -> Option<EditorCommand> {
    let action: &dyn Any = command.action;
    action.downcast_ref().copied()
}

pub(crate) fn side_commands() -> impl Iterator<Item = (SideCommand, &'static str)> {
    all_commands().filter_map(|command| Some((side_of(command)?, command.label)))
}

type StateChange = fn(&mut WorkbenchState, &mut Context<WorkbenchState>);

pub(super) const STATE_COMMANDS: [(&dyn Action, StateChange); 29] = [
    (&SwitchToSurface, |s, cx| s.set_window_mode(Surface, cx)),
    (&SwitchToAgentMode, |s, cx| s.set_window_mode(Agent, cx)),
    (&SwitchToEditorMode, |s, cx| s.set_window_mode(Editor, cx)),
    (&ToggleWindowMode, |s, cx| {
        let next = if s.window_mode == Agent {
            Editor
        } else {
            Agent
        };
        s.set_window_mode(next, cx);
    }),
    (&ToggleSidebar, WorkbenchState::toggle_sidebar),
    (&ToggleRightPane, WorkbenchState::toggle_right_side),
    (&ToggleOverview, WorkbenchState::toggle_overview),
    (&ToggleTerminal, WorkbenchState::toggle_terminal),
    (&NewChat, WorkbenchState::create_new_chat),
    (&FindInChat, |s, cx| {
        if s.window_mode == Agent || s.shows_editor_chat() {
            s.chat_find_open = !s.chat_find_open;
            cx.notify();
        } else {
            cx.propagate();
        }
    }),
    (&OpenQuickOpen, |s, cx| {
        s.show_overlay(ActiveOverlay::QuickOpen, cx)
    }),
    (&OpenCommandPalette, |s, cx| {
        s.show_overlay(ActiveOverlay::CommandPalette, cx)
    }),
    (&OpenChatSearch, |s, cx| {
        s.show_overlay(ActiveOverlay::ChatSearch, cx)
    }),
    (&SearchAllText, |s, cx| {
        s.show_overlay(ActiveOverlay::QuickSearch, cx)
    }),
    (&ShowQuickAccess, |s, cx| {
        s.show_overlay(ActiveOverlay::QuickAccess, cx)
    }),
    (&CloneRepository, |s, cx| {
        s.show_overlay(ActiveOverlay::CloneRepository, cx)
    }),
    (&RediscoverHarnesses, |s, cx| {
        s.start_harness_refresh_with_toast("Refreshing harnesses…", cx);
    }),
    (&ShowMessages, |s, cx| s.show_messages(true, cx)),
    (&OpenSettings, WorkbenchState::open_settings),
    (&ShowWelcome, WorkbenchState::open_welcome),
    (&NavigateBack, WorkbenchState::navigate_back),
    (&NavigateForward, WorkbenchState::navigate_forward),
    (&NextTab, WorkbenchState::next_editor_tab),
    (&PreviousTab, WorkbenchState::previous_editor_tab),
    (&CycleMruNext, |s, cx| s.cycle_mru_editor_tab(true, cx)),
    (&CycleMruPrevious, |s, cx| s.cycle_mru_editor_tab(false, cx)),
    (&ScrollLineUp, |s, cx| {
        EditorView::scroll_active_code_lines(s, cx.entity_id(), 1, cx);
    }),
    (&ScrollLineDown, |s, cx| {
        EditorView::scroll_active_code_lines(s, cx.entity_id(), -1, cx);
    }),
    (&SwitchBranch, WorkbenchState::pick_branch_in_front),
];

pub(crate) fn handle_navigate_mouse_button(
    state: &Entity<WorkbenchState>,
    button: MouseButton,
    cx: &mut App,
) -> bool {
    match button {
        MouseButton::Navigate(NavigationDirection::Back) => {
            state.update(cx, WorkbenchState::navigate_back);
            true
        }
        MouseButton::Navigate(NavigationDirection::Forward) => {
            state.update(cx, WorkbenchState::navigate_forward);
            true
        }
        _ => false,
    }
}

pub(super) fn toggle_theme(
    state: &mut WorkbenchState,
    _: &ToggleTheme,
    window: &mut Window,
    cx: &mut Context<WorkbenchState>,
) {
    let next = match state.theme {
        UiTheme::Light => UiTheme::Dark,
        UiTheme::Dark | UiTheme::System => UiTheme::Light,
    };
    state.set_theme_and_preset(next, state.dark_preset, Some(window), cx);
}

fn apply_ui_zoom(
    state: &mut WorkbenchState,
    next_pct: u16,
    window: &mut Window,
    cx: &mut Context<WorkbenchState>,
) {
    let target = next_pct.clamp(MIN_UI_ZOOM_PCT, MAX_UI_ZOOM_PCT);
    let previous = active_ui_zoom_pct();
    if target == previous {
        return;
    }
    let saved = match state.runtime.settings().ui_appearance() {
        Ok(mut appearance) => {
            appearance.zoom_pct = target;
            match state.runtime.settings().set_ui_appearance(appearance) {
                Ok(saved) => saved,
                Err(err) => {
                    state.push_toast(format!("Could not save zoom: {err}"), true);
                    cx.notify();
                    return;
                }
            }
        }
        Err(err) => {
            state.push_toast(format!("Could not load zoom settings: {err}"), true);
            cx.notify();
            return;
        }
    };
    sync_appearance_tokens(&saved);
    state.editor_settings_revision = state.editor_settings_revision.wrapping_add(1);
    apply_sage_theme_preset(state.theme, state.dark_preset, Some(window), cx);
    if saved.zoom_pct != previous {
        state.push_toast(format!("Zoom: {}%", saved.zoom_pct), false);
    }
    cx.notify();
}

pub(super) fn zoom_in(
    state: &mut WorkbenchState,
    _: &ZoomIn,
    window: &mut Window,
    cx: &mut Context<WorkbenchState>,
) {
    apply_ui_zoom(state, step_ui_zoom_pct(active_ui_zoom_pct(), 1), window, cx);
}

pub(super) fn zoom_out(
    state: &mut WorkbenchState,
    _: &ZoomOut,
    window: &mut Window,
    cx: &mut Context<WorkbenchState>,
) {
    apply_ui_zoom(
        state,
        step_ui_zoom_pct(active_ui_zoom_pct(), -1),
        window,
        cx,
    );
}

pub(super) fn reset_zoom(
    state: &mut WorkbenchState,
    _: &ResetZoom,
    window: &mut Window,
    cx: &mut Context<WorkbenchState>,
) {
    apply_ui_zoom(state, DEFAULT_UI_ZOOM_PCT, window, cx);
}

impl WorkbenchView {
    pub(super) fn on_go_to_message(
        &mut self,
        to: &GoToMessage,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.shown_chat(cx) {
            Some(chat) => chat.update(cx, |chat, cx| chat.go_to(*to, cx)),
            None => cx.propagate(),
        }
    }

    pub(super) fn on_search_in_files(
        &mut self,
        _: &SearchInFiles,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.state.read(cx).window_mode == Editor {
            self.editor_view
                .update(cx, |editor, cx| editor.search_in_files(window, cx));
        }
    }

    pub(super) fn on_editor_command(
        &mut self,
        command: &EditorCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let state = self.state.read(cx);
        if state.window_mode == Editor && command.can_run(state) {
            self.editor_view
                .update(cx, |editor, cx| editor.run_command(*command, window, cx));
        }
    }

    pub(super) fn on_toggle_dictation(
        &mut self,
        _: &ToggleDictation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.state.read(cx).is_recording() {
            self.state
                .update(cx, |state, cx| state.stop_dictation_keeping_words(cx));
        } else if let Some(composer) = self
            .shown_composer(cx)
            .or_else(|| self.surface_view.read(cx).composer_focus(cx))
        {
            composer.dispatch_action(&ToggleDictation, window, cx);
        }
    }

    pub(super) fn on_open_inbox(
        &mut self,
        _: &OpenInbox,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.notch
            .update(cx, |notch, cx| notch.toggle_inbox(window, cx));
    }
}

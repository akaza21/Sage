use std::any::Any;

use gpui::{Action, Context, FocusHandle, Window};
use sage_domain::chat::WorkbenchWindowMode::Editor;

use super::WorkbenchView;
use super::command_list::{Command, all_commands, is_text_action};
use super::keybindings::*;
use crate::agent::MessageStep;
use crate::editor::{EditorCommand, RunSideCommand, SwitchBranch};
use crate::state::{ActiveOverlay, SideCommand, WorkbenchState, prompt_open_project_folder};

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

impl WorkbenchView {
    pub(super) fn on_go_to_previous_message(
        &mut self,
        _: &GoToPreviousMessage,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.go_to_message(MessageStep::Previous, cx);
    }

    pub(super) fn on_go_to_next_message(
        &mut self,
        _: &GoToNextMessage,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.go_to_message(MessageStep::Next, cx);
    }

    pub(super) fn on_go_to_newest_message(
        &mut self,
        _: &GoToNewestMessage,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.go_to_message(MessageStep::Newest, cx);
    }

    fn go_to_message(&self, step: MessageStep, cx: &mut Context<Self>) {
        match self.shown_chat(cx) {
            Some(chat) => chat.update(cx, |chat, cx| chat.go_to_step(step, cx)),
            None => cx.propagate(),
        }
    }

    pub(super) fn on_switch_branch(
        &mut self,
        _: &SwitchBranch,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.state
            .update(cx, |state, cx| state.pick_branch_in_front(cx));
    }

    pub(super) fn on_rediscover_harnesses(
        &mut self,
        _: &RediscoverHarnesses,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.state.update(cx, |state, cx| {
            state.start_harness_refresh_with_toast("Refreshing harnesses…", cx);
        });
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

    pub(super) fn on_show_messages(
        &mut self,
        _: &ShowMessages,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.state
            .update(cx, |state, cx| state.show_messages(true, cx));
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

    pub(super) fn on_open_project_folder(
        &mut self,
        _: &OpenProjectFolder,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        prompt_open_project_folder(self.state.clone(), cx);
    }

    pub(super) fn on_open_settings(
        &mut self,
        _: &OpenSettings,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.state.update(cx, |state, cx| state.open_settings(cx));
    }

    pub(super) fn on_show_welcome(
        &mut self,
        _: &ShowWelcome,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.state.update(cx, |state, cx| state.open_welcome(cx));
    }

    pub(super) fn on_toggle_theme(
        &mut self,
        _: &ToggleTheme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        super::titlebar::toggle_theme(&self.state, window, cx);
    }

    pub(super) fn on_clone_repository(
        &mut self,
        _: &CloneRepository,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_overlay(ActiveOverlay::CloneRepository, cx);
    }

    pub(super) fn on_search_all_text(
        &mut self,
        _: &SearchAllText,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_overlay(ActiveOverlay::QuickSearch, cx);
    }

    pub(super) fn on_show_quick_access(
        &mut self,
        _: &ShowQuickAccess,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_overlay(ActiveOverlay::QuickAccess, cx);
    }
}

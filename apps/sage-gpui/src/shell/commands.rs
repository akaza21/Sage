use std::any::Any;

use gpui::{Action, Context, FocusHandle, Window};
use gpui_component::input::{Copy, Cut, Paste, Redo, SelectAll, Undo};
use sage_domain::chat::WorkbenchWindowMode::Editor;

use super::WorkbenchView;
use super::command_list::{COMMANDS, Command};
use super::keybindings::*;
use crate::editor::RunSideCommand;
use crate::state::{ActiveOverlay, SideCommand, WorkbenchState, prompt_open_project_folder};

const TEXT_ACTIONS: [&(dyn Action + Sync); 6] = [&Copy, &Cut, &Paste, &Redo, &SelectAll, &Undo];

pub(super) struct CommandPlaces {
    pub(super) field_in_use: Option<FocusHandle>,
    pub(super) open_file: Option<FocusHandle>,
    pub(super) window: FocusHandle,
}

impl CommandPlaces {
    pub(super) fn place_of(&self, action: &dyn Action, window: &Window) -> Option<&FocusHandle> {
        let is_text_action = TEXT_ACTIONS.iter().any(|text| text.partial_eq(action));
        let others = self.open_file.iter().chain([&self.window]);
        let others = others.take(if is_text_action { 0 } else { 2 });
        let mut places = self.field_in_use.iter().chain(others);
        places.find(|place| window.is_action_available_in(action, place))
    }

    pub(super) fn shortcut_of(&self, action: &dyn Action, window: &Window) -> String {
        self.place_of(action, window)
            .and_then(|place| window.highest_precedence_binding_for_action_in(action, place))
            .map_or_else(String::new, |binding| keys_text(&binding))
    }
}

pub(super) fn commands_for(state: &WorkbenchState) -> impl Iterator<Item = &'static Command> {
    let has_right_side = state.window_mode != Editor || state.editor_chat().is_some();
    COMMANDS.iter().filter(move |command| {
        command.levels.contains(&state.window_mode)
            && (has_right_side || !ToggleRightPane.partial_eq(command.action))
            && side_of(command).is_none_or(|side| state.can_run_side_command(side))
    })
}

fn side_of(command: &Command) -> Option<SideCommand> {
    let action: &dyn Any = command.action;
    Some(action.downcast_ref::<RunSideCommand>()?.0)
}

pub(crate) fn side_commands() -> impl Iterator<Item = (SideCommand, &'static str)> {
    COMMANDS
        .iter()
        .filter_map(|command| Some((side_of(command)?, command.label)))
}

impl WorkbenchView {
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

    pub(super) fn on_show_messages(
        &mut self,
        _: &ShowMessages,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.state
            .update(cx, |state, cx| state.show_messages(true, cx));
    }

    pub(super) fn on_open_project_folder(
        &mut self,
        _: &OpenProjectFolder,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        prompt_open_project_folder(self.state.clone(), cx);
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

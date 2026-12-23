use std::any::Any;

use gpui::{Action, App, Context, FocusHandle, KeyBinding, Keystroke, Window};
use gpui_component::input::{Copy, Cut, Paste, Redo, SelectAll, Undo};
use gpui_component::kbd::Kbd;
use sage_domain::chat::WorkbenchWindowMode::{self, Agent, Editor, Surface};

use super::WorkbenchView;
use super::keybindings::*;
use crate::browser::keys::{
    BrowserCloseTab, BrowserFindInPage, BrowserFocusAddressBar, BrowserNewTab,
    BrowserToggleCommentMode, BrowserToggleConsole,
};
use crate::editor::diff_tab::{NextChange, PreviousChange};
use crate::editor::{
    FindInFile, FindNext, FindPrevious, GoToLine, GoToSymbol, ReplaceAllInFile, ReplaceInFile,
    RunSideCommand, SaveFile, SwitchBranch,
};
use crate::state::{ActiveOverlay, SideCommand, WorkbenchState, prompt_open_project_folder};
use crate::terminal::{OutputCommand, TerminalCommand};

const EVERYWHERE: &[WorkbenchWindowMode] = &[Surface, Agent, Editor];

pub(super) struct Command {
    pub(super) label: &'static str,
    pub(super) action: &'static (dyn Action + Sync),
    levels: &'static [WorkbenchWindowMode],
}

const fn command(
    label: &'static str,
    action: &'static (dyn Action + Sync),
    levels: &'static [WorkbenchWindowMode],
) -> Command {
    Command {
        label,
        action,
        levels,
    }
}

const TEXT_ACTIONS: [&(dyn Action + Sync); 6] = [&Copy, &Cut, &Paste, &Redo, &SelectAll, &Undo];

const COMMANDS: &[Command] = &[
    command("Browser: Close Tab", &BrowserCloseTab, EVERYWHERE),
    command("Browser: Find in Page", &BrowserFindInPage, EVERYWHERE),
    command(
        "Browser: Focus Address Bar",
        &BrowserFocusAddressBar,
        EVERYWHERE,
    ),
    command("Browser: New Tab", &BrowserNewTab, EVERYWHERE),
    command(
        "Browser: Toggle Comments",
        &BrowserToggleCommentMode,
        EVERYWHERE,
    ),
    command("Browser: Toggle Console", &BrowserToggleConsole, EVERYWHERE),
    command("Chat: Find in Chat", &FindInChat, &[Agent]),
    command("Chat: New Chat", &NewChat, &[Surface, Agent]),
    command("Chat: Search Chats", &OpenChatSearch, &[Surface, Agent]),
    command("Chat: Toggle Overview", &ToggleOverview, &[Agent]),
    command("Copy", &Copy, EVERYWHERE),
    command("Cut", &Cut, EVERYWHERE),
    command("File: Open Folder…", &OpenProjectFolder, EVERYWHERE),
    command("File: Save", &SaveFile, EVERYWHERE),
    command("Find", &FindInFile, EVERYWHERE),
    command("Find Next", &FindNext, EVERYWHERE),
    command("Find Previous", &FindPrevious, EVERYWHERE),
    command("Git: Show Git Output", &OutputCommand::Show, &[Editor]),
    command("Go Back", &NavigateBack, EVERYWHERE),
    command("Go Forward", &NavigateForward, EVERYWHERE),
    command("Go to File…", &OpenQuickOpen, EVERYWHERE),
    command("Git: Switch Branch…", &SwitchBranch, &[Editor]),
    command("Go to Next Change", &NextChange, &[Editor]),
    command("Go to Previous Change", &PreviousChange, &[Editor]),
    command("Go to Line/Column…", &GoToLine, EVERYWHERE),
    command("Go to Symbol in Editor…", &GoToSymbol, EVERYWHERE),
    command(
        "Help: Show Quick Access Options",
        &ShowQuickAccess,
        EVERYWHERE,
    ),
    command("Output: Clear Output", &OutputCommand::Clear, &[Editor]),
    command("Paste", &Paste, EVERYWHERE),
    command("Preferences: Open Settings", &OpenSettings, EVERYWHERE),
    command("Redo", &Redo, EVERYWHERE),
    command("Replace", &ReplaceInFile, EVERYWHERE),
    command("Replace All", &ReplaceAllInFile, EVERYWHERE),
    command("Sage: Mark All Threads Done", &MarkAllDone, &[Surface]),
    command("Sage: Quit", &QuitApp, EVERYWHERE),
    command(
        "Sage: Rediscover Harnesses",
        &RediscoverHarnesses,
        EVERYWHERE,
    ),
    command("Sage: Show What Needs You", &OpenInbox, EVERYWHERE),
    command("Search: Find in Files", &SearchInFiles, &[Editor]),
    command("Search: Quick Search", &SearchAllText, EVERYWHERE),
    command("Select All", &SelectAll, EVERYWHERE),
    command("Terminal: Clear", &TerminalCommand::Clear, &[Editor]),
    command(
        "Terminal: Create New Terminal",
        &TerminalCommand::New,
        &[Editor],
    ),
    command(
        "Terminal: Kill the Active Terminal",
        &TerminalCommand::Kill,
        &[Editor],
    ),
    command(
        "Terminal: Move Down in the List",
        &TerminalCommand::MoveDown,
        &[Editor],
    ),
    command(
        "Terminal: Move Up in the List",
        &TerminalCommand::MoveUp,
        &[Editor],
    ),
    command("Terminal: Rename", &TerminalCommand::Rename, &[Editor]),
    command("Undo", &Undo, EVERYWHERE),
    command("Show Messages", &ShowMessages, EVERYWHERE),
    command("View: Close Editor", &CloseEditorTab, &[Editor]),
    command(
        "View: Switch to Agent",
        &SwitchToAgentMode,
        &[Surface, Editor],
    ),
    command(
        "View: Switch to Editor",
        &SwitchToEditorMode,
        &[Surface, Agent],
    ),
    command(
        "View: Switch to Surface",
        &SwitchToSurface,
        &[Agent, Editor],
    ),
    command("View: Toggle Dark/Light Theme", &ToggleTheme, EVERYWHERE),
    command("View: Toggle Output", &OutputCommand::Toggle, &[Editor]),
    command(
        "View: Toggle Primary Side Bar Visibility",
        &ToggleSidebar,
        EVERYWHERE,
    ),
    command("View: Toggle Chat", &ToggleRightPane, &[Editor]),
    command("View: Toggle Right Pane", &ToggleRightPane, &[Agent]),
    command("View: Toggle Terminal", &ToggleTerminal, EVERYWHERE),
    command(
        "Split Editor",
        &RunSideCommand(SideCommand::SplitRight),
        &[Editor],
    ),
    command(
        "Go to the Other Side",
        &RunSideCommand(SideCommand::FocusOther),
        &[Editor],
    ),
    command(
        "Move Tab to the Right Side",
        &RunSideCommand(SideCommand::MoveTabRight),
        &[Editor],
    ),
    command(
        "Move Tab to the Left Side",
        &RunSideCommand(SideCommand::MoveTabLeft),
        &[Editor],
    ),
    command(
        "Move Tab Forward",
        &RunSideCommand(SideCommand::MoveTabForward),
        &[Editor],
    ),
    command(
        "Move Tab Back",
        &RunSideCommand(SideCommand::MoveTabBack),
        &[Editor],
    ),
    command(
        "Make Both Sides Equally Wide",
        &RunSideCommand(SideCommand::EvenWidths),
        &[Editor],
    ),
    command(
        "Join Both Sides",
        &RunSideCommand(SideCommand::Join),
        &[Editor],
    ),
];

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

pub(crate) fn side_command_keys(side: SideCommand, cx: &App) -> String {
    let keymap = cx.key_bindings();
    let keymap = keymap.borrow();
    let command = RunSideCommand(side);
    let binding = keymap.bindings_for_action(&command).last();
    binding.map_or_else(String::new, keys_text)
}

fn keys_text(binding: &KeyBinding) -> String {
    binding
        .keystrokes()
        .first()
        .map_or_else(String::new, |key| {
            Kbd::format(&Keystroke {
                modifiers: *key.modifiers(),
                key: key.key().into(),
                key_char: None,
            })
        })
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
        if self.state.read(cx).window_mode == WorkbenchWindowMode::Editor {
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

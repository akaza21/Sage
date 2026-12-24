use std::rc::Rc;

use gpui::{Action, App, Entity, FocusHandle, SharedString, Window};
use gpui_base::input::{AddCursorAbove, AddCursorBelow};
use gpui_component::input::{Copy, Cut, Paste, Redo, SelectAll, Undo};
use sage_workbench_store::{EditorValue, UiTheme};

use crate::editor::diff_tab::{NextChange, PreviousChange};
use crate::editor::{
    EditorCommand, EditorView, FindInFile, GoToLine, GoToSymbol, ReplaceInFile, RunSideCommand,
    SaveFile, move_side_bar_label,
};
use crate::shell::commands::side_commands;
use crate::shell::keybindings::{
    CloneRepository, CloseEditorTab, NavigateBack, NavigateForward, OpenCommandPalette,
    OpenProjectFolder, OpenQuickOpen, OpenSettings, SearchInFiles, ShowWelcome, ToggleRightPane,
    ToggleSidebar, ToggleTerminal, ToggleTheme, keys_of,
};
use crate::state::{SettingsSection, WorkbenchState};
use crate::terminal::{OutputCommand, TerminalCommand, TerminalDock};

pub(super) const TITLES: [&str; 7] = [
    "File",
    "Edit",
    "Selection",
    "View",
    "Go",
    "Terminal",
    "Help",
];

type Command = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(Clone)]
pub(super) enum Run {
    Command(Command),
    Submenu(Rc<[MenuItem]>),
}

#[derive(Clone)]
pub(super) enum MenuItem {
    Separator,
    Row {
        label: SharedString,
        keys: Option<String>,
        enabled: bool,
        checked: Option<bool>,
        run: Run,
    },
}

impl MenuItem {
    fn command(
        label: impl Into<SharedString>,
        run: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self::row(label, true, Run::Command(Rc::new(run)))
    }

    pub(super) fn submenu(label: impl Into<SharedString>, items: Rc<[Self]>) -> Self {
        Self::row(label, !items.is_empty(), Run::Submenu(items))
    }

    fn row(label: impl Into<SharedString>, enabled: bool, run: Run) -> Self {
        Self::Row {
            label: label.into(),
            keys: None,
            enabled,
            checked: None,
            run,
        }
    }

    pub(super) const fn is_enabled(&self) -> bool {
        matches!(self, Self::Row { enabled: true, .. })
    }

    fn only_if(mut self, possible: bool) -> Self {
        if let Self::Row { enabled, .. } = &mut self {
            *enabled &= possible;
        }
        self
    }

    fn check(mut self, on: bool) -> Self {
        if let Self::Row { checked, .. } = &mut self {
            *checked = Some(on);
        }
        self
    }
}

pub(super) struct Contents<'a> {
    pub state: &'a Entity<WorkbenchState>,
    pub editor: &'a Entity<EditorView>,
    pub terminal: &'a Entity<TerminalDock>,
    pub targets: [Option<FocusHandle>; 3],
    pub window: &'a Window,
    pub cx: &'a App,
}

impl Contents<'_> {
    pub(super) fn of(&self, title: usize) -> Rc<[MenuItem]> {
        match title {
            0 => self.file(),
            1 => self.edit(),
            2 => self.selection(),
            3 => self.view(),
            4 => self.go(),
            5 => self.terminal(),
            _ => self.help(),
        }
    }

    fn action(&self, label: impl Into<SharedString>, action: impl Action) -> MenuItem {
        let mut targets = self.targets.iter().flatten();
        let target = targets
            .find(|target| self.window.is_action_available_in(&action, target))
            .cloned();
        let keys = Some(keys_of(&action, self.cx)).filter(|keys| !keys.is_empty());
        let enabled = target.is_some();
        let run = move |window: &mut Window, cx: &mut App| {
            if let Some(target) = &target {
                window.focus(target, cx);
                window.dispatch_action(action.boxed_clone(), cx);
            }
        };
        MenuItem::Row {
            label: label.into(),
            keys,
            enabled,
            checked: None,
            run: Run::Command(Rc::new(run)),
        }
    }

    fn change_state(
        &self,
        label: impl Into<SharedString>,
        change: impl Fn(&mut WorkbenchState, &mut gpui::Context<WorkbenchState>) + 'static,
    ) -> MenuItem {
        let state = self.state.clone();
        MenuItem::command(label, move |_, cx| state.update(cx, &change))
    }

    fn run(&self, label: &'static str, command: EditorCommand) -> MenuItem {
        self.action(label, command)
            .only_if(command.can_run(self.state.read(self.cx)))
    }

    fn option(&self, label: &'static str, key: &'static str) -> MenuItem {
        let on = self.state.read(self.cx).is_editor_option_on(key);
        self.change_state(label, move |state, cx| state.toggle_editor_option(key, cx))
            .check(on)
    }

    fn setting(&self, label: &'static str, key: &str, command: EditorCommand) -> MenuItem {
        let value = self.state.read(self.cx).editor_settings.get(key);
        let off = [EditorValue::Bool(false), EditorValue::Text("off")];
        self.run(label, command)
            .check(value.is_some_and(|value| !off.contains(value)))
    }

    fn file(&self) -> Rc<[MenuItem]> {
        let state = self.state.read(self.cx);
        let editor = self.editor.read(self.cx);
        let folders = state.recent_folders();
        let recent = folders
            .iter()
            .map(|project| {
                let folder = (*project).clone();
                let same_name = folders.iter().filter(|other| other.name == project.name);
                let label = match &project.parent_path {
                    Some(parent) if same_name.count() > 1 => format!("{} ({parent})", project.name),
                    _ => project.name.clone(),
                };
                self.change_state(label, move |state, cx| {
                    state.open_recent_folder(&folder, cx)
                })
            })
            .collect();
        let unsaved = editor.has_unsaved_code(self.cx);
        Rc::new([
            self.run("New Untitled Text File", EditorCommand::NewUntitledFile),
            self.run("New File…", EditorCommand::NewFile),
            MenuItem::Separator,
            self.action("Open Folder…", OpenProjectFolder),
            self.action("Clone Repository…", CloneRepository),
            MenuItem::submenu("Open Recent", recent),
            self.run("Reopen Closed Tab", EditorCommand::ReopenClosedTab),
            MenuItem::Separator,
            self.action("Save", SaveFile).only_if(unsaved),
            self.run("Save As…", EditorCommand::SaveAs),
            self.run("Save All", EditorCommand::SaveAll),
            self.setting("Auto Save", "files.autoSave", EditorCommand::ToggleAutoSave),
            MenuItem::Separator,
            self.action("Settings", OpenSettings),
            self.change_state("Keyboard Shortcuts", |state, cx| {
                state.open_settings_section(SettingsSection::Shortcuts, cx);
            }),
            MenuItem::Separator,
            self.run("Revert File", EditorCommand::RevertFile),
            self.action("Close Tab", CloseEditorTab)
                .only_if(state.active_editor_tab_id.is_some()),
            self.run("Close Other Tabs", EditorCommand::CloseOtherTabs),
            self.run("Close Saved Tabs", EditorCommand::CloseSavedTabs),
            self.run("Close All Tabs", EditorCommand::CloseAllTabs),
        ])
    }

    fn edit(&self) -> Rc<[MenuItem]> {
        Rc::new([
            self.action("Undo", Undo),
            self.action("Redo", Redo),
            MenuItem::Separator,
            self.action("Cut", Cut),
            self.action("Copy", Copy),
            self.action("Paste", Paste),
            MenuItem::Separator,
            self.action("Find", FindInFile),
            self.action("Replace", ReplaceInFile),
            self.action("Find in Files", SearchInFiles),
            self.run("Replace in Files", EditorCommand::ReplaceInFiles),
        ])
    }

    fn selection(&self) -> Rc<[MenuItem]> {
        Rc::new([
            self.action("Select All", SelectAll),
            MenuItem::Separator,
            self.action("Add Cursor Above", AddCursorAbove),
            self.action("Add Cursor Below", AddCursorBelow),
        ])
    }

    fn view(&self) -> Rc<[MenuItem]> {
        let state = self.state.read(self.cx);
        let theme = match state.theme {
            UiTheme::Light => "Dark Theme",
            UiTheme::Dark | UiTheme::System => "Light Theme",
        };
        let appearance = Rc::new([
            self.action("Side Bar", ToggleSidebar)
                .check(state.sidebar_open()),
            self.action("Panel", ToggleTerminal)
                .check(state.terminal_open),
            self.action("Chat", ToggleRightPane)
                .check(state.shows_editor_chat())
                .only_if(state.editor_chat().is_some()),
            self.option("Status Bar", "editor.statusBar"),
            self.option("Compact Activity Bar", "workbench.activityBar.compact"),
            MenuItem::Separator,
            self.change_state(move_side_bar_label(state), |state, cx| {
                state.move_editor_side_bar(cx);
            }),
            MenuItem::Separator,
            self.run("Larger Code", EditorCommand::LargerCode),
            self.run("Smaller Code", EditorCommand::SmallerCode),
            MenuItem::Separator,
            self.action(theme, ToggleTheme),
            MenuItem::Separator,
            self.run("Customize Layout…", EditorCommand::CustomizeLayout),
        ]);
        let layout = side_commands().map(|(command, label)| {
            self.action(label, RunSideCommand(command))
                .only_if(state.can_run_side_command(command))
        });
        Rc::new([
            self.action("Command Palette…", OpenCommandPalette),
            MenuItem::Separator,
            MenuItem::submenu("Appearance", appearance),
            MenuItem::submenu("Editor Layout", layout.collect()),
            MenuItem::Separator,
            self.run("Explorer", EditorCommand::ShowExplorer),
            self.action("Search", SearchInFiles),
            self.run("Source Control", EditorCommand::ShowSourceControl),
            self.run("Pull Request", EditorCommand::ShowPullRequest),
            self.action("Output", OutputCommand::Toggle),
            MenuItem::Separator,
            self.setting(
                "Word Wrap",
                "editor.wordWrap",
                EditorCommand::ToggleWordWrap,
            ),
            self.setting(
                "Line Numbers",
                "editor.lineNumbers",
                EditorCommand::ToggleLineNumbers,
            ),
            self.setting(
                "Breadcrumbs",
                "breadcrumbs.enabled",
                EditorCommand::ToggleBreadcrumbs,
            ),
        ])
    }

    fn go(&self) -> Rc<[MenuItem]> {
        let state = self.state.read(self.cx);
        Rc::new([
            self.action("Back", NavigateBack)
                .only_if(state.can_navigate_back()),
            self.action("Forward", NavigateForward)
                .only_if(state.can_navigate_forward()),
            MenuItem::Separator,
            self.action("Go to File…", OpenQuickOpen),
            self.action("Go to Line…", GoToLine),
            self.action("Go to Symbol…", GoToSymbol),
            MenuItem::Separator,
            self.action("Next Change", NextChange),
            self.action("Previous Change", PreviousChange),
        ])
    }

    fn terminal(&self) -> Rc<[MenuItem]> {
        let state = self.state.read(self.cx);
        let running = state.terminal_open && self.terminal.read(self.cx).active_tab_id().is_some();
        Rc::new([
            self.action("New Terminal", TerminalCommand::New)
                .only_if(state.active_project.is_some()),
            MenuItem::Separator,
            self.action("Clear Terminal", TerminalCommand::Clear)
                .only_if(running),
            self.action("Kill Terminal", TerminalCommand::Kill)
                .only_if(running),
            MenuItem::Separator,
            self.run("Run Selected Text", EditorCommand::RunSelectedText)
                .only_if(self.editor.read(self.cx).has_selected_text(self.cx)),
        ])
    }

    fn help(&self) -> Rc<[MenuItem]> {
        Rc::new([
            self.action("Welcome", ShowWelcome),
            self.change_state("Set Up Sage…", |state, cx| state.open_onboarding(cx)),
            self.action("Command Palette…", OpenCommandPalette),
        ])
    }
}

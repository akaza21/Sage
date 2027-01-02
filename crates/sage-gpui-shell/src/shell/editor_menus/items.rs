use gpui::{Action, App, Entity, FocusHandle, SharedString, Window};
use gpui_base::input::{AddCursorAbove, AddCursorBelow};
use gpui_component::input::{Copy, Cut, Paste, Redo, SelectAll, ShowCompletions, Undo};
use sage_workbench_store::{EditorValue, UiTheme};

use crate::shell::command_list::side_commands;
use crate::shell::keybindings::{
    AddFolderToProject, CloneRepository, CloseEditorTab, NavigateBack, NavigateForward,
    OpenCommandPalette, OpenProjectFolder, OpenQuickOpen, OpenSettings, ResetZoom, SearchInFiles,
    ShowWelcome, ToggleRightPane, ToggleSidebar, ToggleTerminal, ToggleTheme, ZoomIn, ZoomOut,
    keys_of,
};
use sage_gpui_core::state::WorkbenchState;
use sage_gpui_core::terminal::{OutputCommand, TerminalCommand, TerminalDock};
use sage_gpui_core::ui::ContextMenuItem;
use sage_gpui_editor::editor::diff_tab::{NextChange, PreviousChange};
use sage_gpui_editor::editor::{
    EditorCommand, EditorView, FindInFile, GoToLine, GoToSymbol, ReplaceInFile, RunSideCommand,
    SaveFile, move_side_bar_label,
};

pub(super) const TITLES: [&str; 7] = [
    "File",
    "Edit",
    "Selection",
    "View",
    "Go",
    "Terminal",
    "Help",
];

type Groups = Vec<Vec<ContextMenuItem>>;

pub(super) struct Contents<'a> {
    pub state: &'a Entity<WorkbenchState>,
    pub editor: &'a Entity<EditorView>,
    pub terminal: &'a Entity<TerminalDock>,
    pub targets: [Option<FocusHandle>; 3],
    pub window: &'a Window,
    pub cx: &'a App,
}

impl Contents<'_> {
    pub(super) fn of(&self, title: usize) -> Groups {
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

    fn action(&self, label: impl Into<SharedString>, action: impl Action) -> ContextMenuItem {
        let mut targets = self.targets.iter().flatten();
        let target = targets
            .find(|target| self.window.is_action_available_in(&action, target))
            .cloned();
        let (keys, enabled) = (keys_of(&action, self.cx), target.is_some());
        item(label, move |window, cx| {
            if let Some(target) = &target {
                window.focus(target, cx);
                window.dispatch_action(action.boxed_clone(), cx);
            }
        })
        .keys(keys)
        .only_if(enabled)
    }

    fn change_state(
        &self,
        label: impl Into<SharedString>,
        change: impl Fn(&mut WorkbenchState, &mut gpui::Context<WorkbenchState>) + 'static,
    ) -> ContextMenuItem {
        let state = self.state.clone();
        item(label, move |_, cx| state.update(cx, &change))
    }

    fn run(&self, label: &'static str, command: EditorCommand) -> ContextMenuItem {
        self.action(label, command)
            .only_if(command.can_run(self.state.read(self.cx)))
    }

    fn option(&self, label: &'static str, key: &'static str) -> ContextMenuItem {
        let on = self.state.read(self.cx).is_editor_option_on(key);
        self.change_state(label, move |state, cx| state.toggle_editor_option(key, cx))
            .checked(on)
    }

    fn setting(&self, label: &'static str, key: &str, command: EditorCommand) -> ContextMenuItem {
        let value = self.state.read(self.cx).editor_settings.get(key);
        let off = [EditorValue::Bool(false), EditorValue::Text("off")];
        self.run(label, command)
            .checked(value.is_some_and(|value| !off.contains(value)))
    }

    fn file(&self) -> Groups {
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
        vec![
            vec![
                self.run("New Untitled Text File", EditorCommand::NewUntitledFile),
                self.run("New File…", EditorCommand::NewFile),
            ],
            vec![
                self.action("Open Folder…", OpenProjectFolder),
                self.action("Add Folder to Project…", AddFolderToProject)
                    .only_if(
                        state
                            .active_project
                            .as_ref()
                            .is_some_and(|p| !p.is_internal),
                    ),
                self.action("Clone Repository…", CloneRepository),
                submenu("Open Recent", vec![recent]),
                self.run("Reopen Closed Tab", EditorCommand::ReopenClosedTab),
            ],
            vec![
                self.action("Save", SaveFile).only_if(unsaved),
                self.run("Save As…", EditorCommand::SaveAs),
                self.run("Save All", EditorCommand::SaveAll),
                self.setting("Auto Save", "files.autoSave", EditorCommand::ToggleAutoSave),
            ],
            vec![
                self.action("Settings", OpenSettings),
                self.run("Keyboard Shortcuts", EditorCommand::KeyboardShortcuts),
            ],
            vec![
                self.run("Revert File", EditorCommand::RevertFile),
                self.action("Close Tab", CloseEditorTab)
                    .only_if(state.active_editor_tab_id.is_some()),
                self.run("Close Other Tabs", EditorCommand::CloseOtherTabs),
                self.run("Close Saved Tabs", EditorCommand::CloseSavedTabs),
                self.run("Close All Tabs", EditorCommand::CloseAllTabs),
            ],
        ]
    }

    fn edit(&self) -> Groups {
        vec![
            vec![self.action("Undo", Undo), self.action("Redo", Redo)],
            vec![
                self.action("Cut", Cut),
                self.action("Copy", Copy),
                self.action("Paste", Paste),
            ],
            vec![
                self.action("Find", FindInFile),
                self.action("Replace", ReplaceInFile),
                self.action("Find in Files", SearchInFiles),
                self.run("Replace in Files", EditorCommand::ReplaceInFiles),
            ],
            vec![self.action("Trigger Suggest", ShowCompletions)],
        ]
    }

    fn selection(&self) -> Groups {
        vec![
            vec![self.action("Select All", SelectAll)],
            vec![
                self.action("Add Cursor Above", AddCursorAbove),
                self.action("Add Cursor Below", AddCursorBelow),
            ],
        ]
    }

    fn view(&self) -> Groups {
        let state = self.state.read(self.cx);
        let theme = match state.theme {
            UiTheme::Light => "Dark Theme",
            UiTheme::Dark | UiTheme::System => "Light Theme",
        };
        let appearance = vec![
            vec![
                self.action("Side Bar", ToggleSidebar)
                    .checked(state.sidebar_open()),
                self.action("Panel", ToggleTerminal)
                    .checked(state.shows_editor_panel()),
                self.action("Chat", ToggleRightPane)
                    .checked(state.shows_editor_chat())
                    .only_if(state.editor_chat().is_some()),
                self.option("Status Bar", "editor.statusBar"),
                self.option("Compact Activity Bar", "workbench.activityBar.compact"),
            ],
            vec![self.change_state(move_side_bar_label(state), |state, cx| {
                state.move_editor_side_bar(cx);
            })],
            vec![
                self.action("Zoom In", ZoomIn),
                self.action("Zoom Out", ZoomOut),
                self.action("Reset Zoom", ResetZoom),
            ],
            vec![
                self.run("Larger Code", EditorCommand::LargerCode),
                self.run("Smaller Code", EditorCommand::SmallerCode),
            ],
            vec![self.action(theme, ToggleTheme)],
            vec![self.run("Customize Layout…", EditorCommand::CustomizeLayout)],
        ];
        let layout = side_commands().map(|(command, label)| {
            self.action(label, RunSideCommand(command))
                .only_if(state.can_run_side_command(command))
        });
        vec![
            vec![self.action("Command Palette…", OpenCommandPalette)],
            vec![
                submenu("Appearance", appearance),
                submenu("Editor Layout", vec![layout.collect()]),
            ],
            vec![
                self.run("Explorer", EditorCommand::ShowExplorer),
                self.action("Search", SearchInFiles),
                self.run("Source Control", EditorCommand::ShowSourceControl),
                self.run("Pull Request", EditorCommand::ShowPullRequest),
                self.action("Output", OutputCommand::Toggle),
            ],
            vec![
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
            ],
        ]
    }

    fn go(&self) -> Groups {
        let state = self.state.read(self.cx);
        vec![
            vec![
                self.action("Back", NavigateBack)
                    .only_if(state.can_navigate_back()),
                self.action("Forward", NavigateForward)
                    .only_if(state.can_navigate_forward()),
            ],
            vec![
                self.action("Go to File…", OpenQuickOpen),
                self.action("Go to Line…", GoToLine),
                self.action("Go to Symbol…", GoToSymbol),
            ],
            vec![
                self.action("Next Change", NextChange),
                self.action("Previous Change", PreviousChange),
            ],
        ]
    }

    fn terminal(&self) -> Groups {
        let state = self.state.read(self.cx);
        let running = state.terminal_open && self.terminal.read(self.cx).active_tab_id().is_some();
        vec![
            vec![
                self.action("New Terminal", TerminalCommand::New)
                    .only_if(state.active_project.is_some()),
            ],
            vec![
                self.action("Clear Terminal", TerminalCommand::Clear)
                    .only_if(running),
                self.action("Kill Terminal", TerminalCommand::Kill)
                    .only_if(running),
            ],
            vec![
                self.run("Run Selected Text", EditorCommand::RunSelectedText)
                    .only_if(self.editor.read(self.cx).has_selected_text(self.cx)),
            ],
        ]
    }

    fn help(&self) -> Groups {
        vec![vec![
            self.action("Welcome", ShowWelcome),
            self.change_state("Set Up Sage…", |state, cx| state.open_onboarding(cx)),
            self.action("Command Palette…", OpenCommandPalette),
        ]]
    }
}

fn item(
    label: impl Into<SharedString>,
    run: impl Fn(&mut Window, &mut App) + 'static,
) -> ContextMenuItem {
    let label = label.into();
    ContextMenuItem::new(format!("editor-menu-{label}"), label, run)
}

pub(super) fn submenu(label: &'static str, groups: Groups) -> ContextMenuItem {
    ContextMenuItem::submenu(format!("editor-menu-{label}"), label, groups)
}

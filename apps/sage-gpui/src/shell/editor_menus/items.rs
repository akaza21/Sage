use std::cmp::Reverse;
use std::rc::Rc;

use gpui::{Action, App, Entity, FocusHandle, SharedString, Window};
use gpui_base::input::{AddCursorAbove, AddCursorBelow};
use gpui_component::input::{Copy, Cut, Paste, Redo, SelectAll, Undo};
use gpui_component::kbd::Kbd;
use sage_workbench_store::{EditorValue, UiTheme};

use crate::editor::{
    EditorView, FindInFile, GoToLine, GoToSymbol, ReplaceInFile, RunSideCommand, SaveFile,
};
use crate::shell::commands::{COMMANDS, CommandId};
use crate::shell::keybindings::{
    CloseEditorTab, NavigateBack, NavigateForward, OpenCommandPalette, OpenQuickOpen, OpenSettings,
    ToggleRightPane, ToggleSidebar, ToggleTerminal, ToggleTheme,
};
use crate::state::{ActiveOverlay, EditorRailTab, WorkbenchState, prompt_open_project_folder};
use crate::terminal::TerminalDock;

pub(super) const TITLES: [&str; 7] = [
    "File",
    "Edit",
    "Selection",
    "View",
    "Go",
    "Terminal",
    "Help",
];

const MAX_RECENT: usize = 10;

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
        let keymap = self.cx.key_bindings();
        let keys = keymap
            .borrow()
            .bindings_for_action(&action)
            .next_back()
            .and_then(|binding| binding.keystrokes().first())
            .map(|key| Kbd::format(key.inner()));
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

    fn show_side_bar(&self, label: &'static str, tab: EditorRailTab) -> MenuItem {
        self.change_state(label, move |state, cx| state.show_editor_side_bar(tab, cx))
    }

    fn setting(&self, label: &'static str, key: &'static str) -> MenuItem {
        let settings = &self.state.read(self.cx).editor_settings;
        let on = settings.get(key) == Some(&EditorValue::Bool(true));
        self.change_state(label, move |state, cx| {
            state.save_editor_setting(key, serde_json::Value::Bool(!on), cx);
        })
        .check(on)
    }

    fn file(&self) -> Rc<[MenuItem]> {
        let state = self.state.read(self.cx);
        let editor = self.editor.read(self.cx);
        let open_id = state.active_project.as_ref().map(|project| &project.id);
        let others = state.projects.iter();
        let mut others: Vec<_> = others
            .filter(|project| Some(&project.id) != open_id)
            .collect();
        others.sort_by_key(|project| Reverse(project.last_opened_at));
        let recent = others
            .into_iter()
            .take(MAX_RECENT)
            .map(|project| {
                let id = project.id.clone();
                self.change_state(project.name.clone(), move |state, cx| {
                    state.open_project_folder(&id, cx);
                })
            })
            .collect();
        let (new_file, revert) = (self.editor.clone(), self.editor.clone());
        let picker = self.state.clone();
        let unsaved = editor.has_unsaved_code(self.cx);
        Rc::new([
            MenuItem::command("New File…", move |_, cx| {
                new_file.update(cx, |editor, cx| editor.start_new_file(cx));
            })
            .only_if(open_id.is_some()),
            MenuItem::Separator,
            MenuItem::command("Open Folder…", move |_, cx| {
                prompt_open_project_folder(picker.clone(), cx);
            }),
            MenuItem::submenu("Open Recent", recent),
            MenuItem::Separator,
            self.action("Save", SaveFile).only_if(unsaved),
            MenuItem::Separator,
            self.action("Settings", OpenSettings),
            MenuItem::Separator,
            MenuItem::command("Revert File", move |_, cx| {
                revert.update(cx, |editor, cx| editor.revert_active_file(cx));
            })
            .only_if(unsaved),
            self.action("Close Tab", CloseEditorTab)
                .only_if(state.active_editor_tab_id.is_some()),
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
            self.show_side_bar("Find in Files", EditorRailTab::Search),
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
        let shows_status = state.show_editor_status_bar;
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
            self.change_state("Status Bar", move |state, cx| {
                state.set_show_editor_status_bar(!shows_status, cx);
            })
            .check(shows_status),
            MenuItem::Separator,
            self.action(theme, ToggleTheme),
        ]);
        let layout = COMMANDS.iter().filter_map(|spec| match spec.id {
            CommandId::Side(command) => Some(
                self.action(spec.label, RunSideCommand(command))
                    .only_if(state.can_run_side_command(command)),
            ),
            _ => None,
        });
        Rc::new([
            self.action("Command Palette…", OpenCommandPalette),
            MenuItem::Separator,
            MenuItem::submenu("Appearance", appearance),
            MenuItem::submenu("Editor Layout", layout.collect()),
            MenuItem::Separator,
            self.show_side_bar("Explorer", EditorRailTab::Explorer),
            self.show_side_bar("Search", EditorRailTab::Search),
            self.show_side_bar("Source Control", EditorRailTab::Git),
            MenuItem::Separator,
            self.setting("Word Wrap", "editor.wordWrap"),
            self.setting("Line Numbers", "editor.lineNumbers"),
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
        ])
    }

    fn terminal(&self) -> Rc<[MenuItem]> {
        let state = self.state.read(self.cx);
        let running = state.terminal_open && self.terminal.read(self.cx).active_tab_id().is_some();
        let (opened, new) = (self.state.clone(), self.terminal.clone());
        let (cleared, closed) = (self.terminal.clone(), self.terminal.clone());
        Rc::new([
            MenuItem::command("New Terminal", move |_, cx| {
                new.update(cx, |dock, cx| dock.open_or_spawn_tab(true, cx));
                opened.update(cx, |state, cx| {
                    state.terminal_open = true;
                    cx.notify();
                });
            })
            .only_if(state.active_project.is_some()),
            MenuItem::Separator,
            MenuItem::command("Clear Terminal", move |_, cx| {
                cleared.update(cx, |dock, cx| dock.clear_active(cx));
            })
            .only_if(running),
            MenuItem::command("Close Terminal", move |_, cx| {
                closed.update(cx, |dock, cx| {
                    if let Some(tab) = dock.active_tab_id() {
                        dock.close_tab_by_id(tab, cx);
                    }
                });
            })
            .only_if(running),
        ])
    }

    fn help(&self) -> Rc<[MenuItem]> {
        Rc::new([
            self.change_state("Welcome", |state, cx| {
                state.overlay = Some(ActiveOverlay::Onboarding);
                cx.notify();
            }),
            self.action("Command Palette…", OpenCommandPalette),
        ])
    }
}

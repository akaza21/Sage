//! Command Palette catalog and action execution for the GPUI shell.

use gpui::{App, Context, Entity, Window};
use gpui_component::IconName;
use sage_domain::chat::WorkbenchWindowMode;

use crate::platform::label;
use crate::state::{ActiveOverlay, SideCommand, WorkbenchState};

use super::overlays::OverlayHost;
use super::titlebar;

#[cfg(target_os = "macos")]
const SHORTCUT_SURFACE: &str = "Cmd+1";
#[cfg(not(target_os = "macos"))]
const SHORTCUT_SURFACE: &str = "Ctrl+1";

#[cfg(target_os = "macos")]
const SHORTCUT_AGENT_MODE: &str = "Cmd+2";
#[cfg(not(target_os = "macos"))]
const SHORTCUT_AGENT_MODE: &str = "Ctrl+2";

#[cfg(target_os = "macos")]
const SHORTCUT_EDITOR_MODE: &str = "Cmd+3";
#[cfg(not(target_os = "macos"))]
const SHORTCUT_EDITOR_MODE: &str = "Ctrl+3";

#[cfg(target_os = "macos")]
const SHORTCUT_NEW_CHAT: &str = "Cmd+N";
#[cfg(not(target_os = "macos"))]
const SHORTCUT_NEW_CHAT: &str = "Ctrl+N";

#[cfg(target_os = "macos")]
const SHORTCUT_SEARCH_CHATS: &str = "Cmd+K";
#[cfg(not(target_os = "macos"))]
const SHORTCUT_SEARCH_CHATS: &str = "Ctrl+K";

#[cfg(target_os = "macos")]
const SHORTCUT_QUICK_OPEN: &str = "Cmd+P";
#[cfg(not(target_os = "macos"))]
const SHORTCUT_QUICK_OPEN: &str = "Ctrl+P";

#[cfg(target_os = "macos")]
const SHORTCUT_SIDEBAR: &str = "Cmd+B";
#[cfg(not(target_os = "macos"))]
const SHORTCUT_SIDEBAR: &str = "Ctrl+B";

#[cfg(target_os = "macos")]
const SHORTCUT_OVERVIEW: &str = "Cmd+Alt+O";
#[cfg(not(target_os = "macos"))]
const SHORTCUT_OVERVIEW: &str = "Ctrl+Alt+O";

#[cfg(target_os = "macos")]
const SHORTCUT_TERMINAL: &str = "Cmd+J";
#[cfg(not(target_os = "macos"))]
const SHORTCUT_TERMINAL: &str = "Ctrl+J";

#[cfg(target_os = "macos")]
const SHORTCUT_FIND_CHAT: &str = "Cmd+F";
#[cfg(not(target_os = "macos"))]
const SHORTCUT_FIND_CHAT: &str = "Ctrl+F";

#[cfg(target_os = "macos")]
const SHORTCUT_THEME: &str = "Cmd+Shift+L";
#[cfg(not(target_os = "macos"))]
const SHORTCUT_THEME: &str = "Ctrl+Shift+L";

#[cfg(target_os = "macos")]
const SHORTCUT_SETTINGS: &str = "Cmd+,";
#[cfg(not(target_os = "macos"))]
const SHORTCUT_SETTINGS: &str = "Ctrl+,";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandId {
    NewChat,
    SearchChats,
    QuickOpen,
    SwitchToSurface,
    SwitchToAgent,
    SwitchToEditor,
    ToggleSidebar,
    ToggleRightPane,
    ToggleOverview,
    ToggleTerminal,
    FindInChat,
    OpenProjectFolder,
    ToggleTheme,
    OpenSettings,
    RediscoverHarnesses,
    Side(SideCommand),
}

pub struct CommandSpec {
    pub id: CommandId,
    pub label: &'static str,
    pub shortcut: &'static str,
    pub icon: IconName,
}

const SPLIT_KEYS: &str = label("Cmd+\\", "Ctrl+\\");
const MOVE_RIGHT_KEYS: &str = label("Cmd+Alt+Right", "Ctrl+Alt+Right");
const MOVE_LEFT_KEYS: &str = label("Cmd+Alt+Left", "Ctrl+Alt+Left");
const TAB_FORWARD_KEYS: &str = label("Cmd+Shift+PageDown", "Ctrl+Shift+PageDown");
const TAB_BACK_KEYS: &str = label("Cmd+Shift+PageUp", "Ctrl+Shift+PageUp");

const fn side_command(
    command: SideCommand,
    label: &'static str,
    shortcut: &'static str,
) -> CommandSpec {
    CommandSpec {
        id: CommandId::Side(command),
        label,
        shortcut,
        icon: IconName::PanelRight,
    }
}

pub const COMMANDS: &[CommandSpec] = &[
    CommandSpec {
        id: CommandId::NewChat,
        label: "New Chat",
        shortcut: SHORTCUT_NEW_CHAT,
        icon: IconName::Plus,
    },
    CommandSpec {
        id: CommandId::SearchChats,
        label: "Search Chats",
        shortcut: SHORTCUT_SEARCH_CHATS,
        icon: IconName::Search,
    },
    CommandSpec {
        id: CommandId::QuickOpen,
        label: "Quick Open File",
        shortcut: SHORTCUT_QUICK_OPEN,
        icon: IconName::FileText,
    },
    CommandSpec {
        id: CommandId::SwitchToEditor,
        label: "Switch to Editor Mode",
        shortcut: SHORTCUT_EDITOR_MODE,
        icon: IconName::FileText,
    },
    CommandSpec {
        id: CommandId::SwitchToAgent,
        label: "Switch to Agent Mode",
        shortcut: SHORTCUT_AGENT_MODE,
        icon: IconName::Bot,
    },
    CommandSpec {
        id: CommandId::SwitchToSurface,
        label: "Switch to Surface",
        shortcut: SHORTCUT_SURFACE,
        icon: IconName::LayoutDashboard,
    },
    CommandSpec {
        id: CommandId::ToggleSidebar,
        label: "Toggle Sidebar",
        shortcut: SHORTCUT_SIDEBAR,
        icon: IconName::PanelLeft,
    },
    CommandSpec {
        id: CommandId::ToggleRightPane,
        label: "Toggle Right Pane",
        shortcut: "",
        icon: IconName::PanelRight,
    },
    CommandSpec {
        id: CommandId::ToggleOverview,
        label: "Toggle Chat Overview",
        shortcut: SHORTCUT_OVERVIEW,
        icon: IconName::Inbox,
    },
    CommandSpec {
        id: CommandId::ToggleTerminal,
        label: "Toggle Terminal",
        shortcut: SHORTCUT_TERMINAL,
        icon: IconName::SquareTerminal,
    },
    CommandSpec {
        id: CommandId::FindInChat,
        label: "Find in Chat",
        shortcut: SHORTCUT_FIND_CHAT,
        icon: IconName::Search,
    },
    CommandSpec {
        id: CommandId::OpenProjectFolder,
        label: "Open Project Folder",
        shortcut: "",
        icon: IconName::FolderOpen,
    },
    CommandSpec {
        id: CommandId::ToggleTheme,
        label: "Toggle Theme Dark/Light",
        shortcut: SHORTCUT_THEME,
        icon: IconName::Palette,
    },
    CommandSpec {
        id: CommandId::OpenSettings,
        label: "Open Settings",
        shortcut: SHORTCUT_SETTINGS,
        icon: IconName::Settings,
    },
    CommandSpec {
        id: CommandId::RediscoverHarnesses,
        label: "Rediscover Harnesses",
        shortcut: "",
        icon: IconName::RefreshCw,
    },
    side_command(SideCommand::SplitRight, "Split Editor", SPLIT_KEYS),
    side_command(SideCommand::FocusOther, "Go to the Other Side", "F6"),
    side_command(
        SideCommand::MoveTabRight,
        "Move Tab to the Right Side",
        MOVE_RIGHT_KEYS,
    ),
    side_command(
        SideCommand::MoveTabLeft,
        "Move Tab to the Left Side",
        MOVE_LEFT_KEYS,
    ),
    side_command(
        SideCommand::MoveTabForward,
        "Move Tab Forward",
        TAB_FORWARD_KEYS,
    ),
    side_command(SideCommand::MoveTabBack, "Move Tab Back", TAB_BACK_KEYS),
    side_command(SideCommand::EvenWidths, "Make Both Sides Equally Wide", ""),
    side_command(SideCommand::Join, "Join Both Sides", ""),
];

pub fn filter_commands(query: &str) -> Vec<&'static CommandSpec> {
    filter_commands_for_mode(query, None)
}

pub fn filter_commands_for_mode(
    query: &str,
    mode: Option<WorkbenchWindowMode>,
) -> Vec<&'static CommandSpec> {
    let needle = query.trim().to_lowercase();
    COMMANDS
        .iter()
        .filter(|spec| {
            let mode_ok = !matches!(
                (mode, spec.id),
                (
                    Some(WorkbenchWindowMode::Editor),
                    CommandId::SwitchToEditor
                        | CommandId::NewChat
                        | CommandId::SearchChats
                        | CommandId::ToggleRightPane
                        | CommandId::ToggleOverview
                        | CommandId::FindInChat
                ) | (Some(WorkbenchWindowMode::Agent), CommandId::SwitchToAgent)
                    | (
                        Some(WorkbenchWindowMode::Surface),
                        CommandId::SwitchToSurface
                            | CommandId::ToggleRightPane
                            | CommandId::ToggleOverview
                            | CommandId::FindInChat
                    )
                    | (
                        Some(WorkbenchWindowMode::Agent | WorkbenchWindowMode::Surface),
                        CommandId::Side(_)
                    )
            );
            mode_ok
                && (needle.is_empty()
                    || spec.label.to_lowercase().contains(&needle)
                    || spec.shortcut.to_lowercase().contains(&needle))
        })
        .collect()
}

pub(super) fn execute_command(
    cmd: CommandId,
    state: &Entity<WorkbenchState>,
    window: &mut Window,
    cx: &mut Context<OverlayHost>,
) {
    match cmd {
        CommandId::NewChat => create_new_chat(state, cx),
        CommandId::SearchChats => {
            state.update(cx, |s, cx| {
                s.overlay = Some(ActiveOverlay::ChatSearch);
                cx.notify();
            });
        }
        CommandId::QuickOpen => {
            state.update(cx, |s, cx| {
                s.overlay = Some(ActiveOverlay::QuickOpen);
                cx.notify();
            });
        }
        CommandId::SwitchToSurface => {
            state.update(cx, |s, cx| {
                s.set_window_mode(WorkbenchWindowMode::Surface, cx)
            });
        }
        CommandId::SwitchToAgent => {
            state.update(cx, |s, cx| {
                s.set_window_mode(WorkbenchWindowMode::Agent, cx)
            });
        }
        CommandId::SwitchToEditor => {
            state.update(cx, |s, cx| {
                s.set_window_mode(WorkbenchWindowMode::Editor, cx)
            });
        }
        CommandId::ToggleSidebar => {
            state.update(cx, |s, cx| s.toggle_sidebar(cx));
        }
        CommandId::ToggleRightPane => {
            state.update(cx, |s, cx| {
                if s.window_mode == WorkbenchWindowMode::Agent {
                    let next = !s.right_pane_open;
                    s.set_right_pane(next, false, cx);
                }
            });
        }
        CommandId::ToggleOverview => {
            state.update(cx, |s, cx| s.toggle_overview(cx));
        }
        CommandId::ToggleTerminal => {
            state.update(cx, |s, cx| s.toggle_terminal(cx));
        }
        CommandId::FindInChat => {
            state.update(cx, |s, cx| {
                if s.window_mode == WorkbenchWindowMode::Agent {
                    s.chat_find_open = !s.chat_find_open;
                    cx.notify();
                }
            });
        }
        CommandId::OpenProjectFolder => pick_project_folder(state, cx),
        CommandId::ToggleTheme => titlebar::toggle_theme(state, window, cx),
        CommandId::OpenSettings => {
            state.update(cx, |s, cx| s.open_settings(cx));
        }
        CommandId::Side(command) => {
            state.update(cx, |s, cx| s.run_side_command(command, cx));
        }
        CommandId::RediscoverHarnesses => {
            state.update(cx, |s, cx| {
                s.start_harness_refresh_with_toast("Refreshing harnesses…", cx);
            });
        }
    }
}

fn create_new_chat(state: &Entity<WorkbenchState>, cx: &mut App) {
    state.update(cx, |s, cx| {
        s.create_projectless_new_chat(cx);
    });
}

fn pick_project_folder(state: &Entity<WorkbenchState>, cx: &mut Context<OverlayHost>) {
    let receiver = cx.prompt_for_paths(gpui::PathPromptOptions {
        files: false,
        directories: true,
        multiple: false,
        prompt: Some("Open Project Folder".into()),
    });
    let state = state.clone();
    cx.spawn(async move |_, cx| {
        let Ok(Ok(Some(paths))) = receiver.await else {
            return;
        };
        let Some(folder) = paths.into_iter().next() else {
            return;
        };
        cx.update(|cx| {
            state.update(cx, |s, cx| match s.runtime.create_project(&folder) {
                Ok(_) => {
                    s.reload_bootstrap();
                    s.push_toast(format!("Opened {}", folder.display()), false);
                    cx.notify();
                }
                Err(err) => {
                    s.push_toast(format!("Open project failed: {err}"), true);
                    cx.notify();
                }
            });
        });
    })
    .detach();
}

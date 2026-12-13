//! Command Palette catalog and action execution for the GPUI shell.

use gpui::{App, Context, Entity, Window};
use gpui_component::IconName;
use sage_domain::chat::WorkbenchWindowMode;

use crate::state::WorkbenchState;

use super::overlays::OverlayHost;
use super::titlebar;

#[derive(Clone, Copy)]
pub(super) enum CommandId {
    SwitchToAgent,
    SwitchToEditor,
    NewChat,
    OpenProjectFolder,
    ToggleTheme,
    ToggleTerminal,
    OpenSettings,
    RediscoverHarnesses,
}

pub(super) struct CommandSpec {
    pub(super) id: CommandId,
    pub(super) label: &'static str,
    pub(super) shortcut: &'static str,
    pub(super) icon: IconName,
}

pub(super) const COMMANDS: &[CommandSpec] = &[
    CommandSpec {
        id: CommandId::SwitchToAgent,
        label: "Switch to Agent Mode",
        shortcut: "Ctrl+1",
        icon: IconName::Bot,
    },
    CommandSpec {
        id: CommandId::SwitchToEditor,
        label: "Switch to Editor Mode",
        shortcut: "Ctrl+2",
        icon: IconName::FileText,
    },
    CommandSpec {
        id: CommandId::NewChat,
        label: "New Chat",
        shortcut: "",
        icon: IconName::Plus,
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
        shortcut: "",
        icon: IconName::Palette,
    },
    CommandSpec {
        id: CommandId::ToggleTerminal,
        label: "Toggle Terminal Dock",
        shortcut: "Ctrl+`",
        icon: IconName::SquareTerminal,
    },
    CommandSpec {
        id: CommandId::OpenSettings,
        label: "Open Settings",
        shortcut: "Ctrl+,",
        icon: IconName::Settings,
    },
    CommandSpec {
        id: CommandId::RediscoverHarnesses,
        label: "Rediscover Harnesses",
        shortcut: "",
        icon: IconName::RefreshCw,
    },
];

pub(super) fn filter_commands(query: &str) -> Vec<&'static CommandSpec> {
    let needle = query.trim().to_lowercase();
    COMMANDS
        .iter()
        .filter(|spec| needle.is_empty() || spec.label.to_lowercase().contains(&needle))
        .collect()
}

pub(super) fn execute_command(
    cmd: CommandId,
    state: &Entity<WorkbenchState>,
    window: &mut Window,
    cx: &mut Context<OverlayHost>,
) {
    match cmd {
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
        CommandId::NewChat => create_new_chat(state, cx),
        CommandId::OpenProjectFolder => pick_project_folder(state, cx),
        CommandId::ToggleTheme => titlebar::toggle_theme(state, window, cx),
        CommandId::ToggleTerminal => {
            state.update(cx, |s, cx| {
                s.terminal_open = !s.terminal_open;
                cx.notify();
            });
        }
        CommandId::OpenSettings => {
            state.update(cx, |s, cx| s.open_settings(cx));
        }
        CommandId::RediscoverHarnesses => {
            state.update(cx, |s, cx| {
                s.runtime.spawn_refresh_harnesses_and_caches();
                s.push_toast("Refreshing harness discovery and caches…", false);
                cx.notify();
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

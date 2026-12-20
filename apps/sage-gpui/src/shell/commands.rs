//! Command Palette catalog and action execution for the GPUI shell.

use gpui::{Context, Entity, Window};
use gpui_component::IconName;
use sage_domain::chat::WorkbenchWindowMode;

use crate::platform::label as cmd_shortcut;
use crate::state::{ActiveOverlay, WorkbenchState};

use super::overlays::OverlayHost;
use super::titlebar;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandId {
    NewChat,
    SearchChats,
    QuickOpen,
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
}

pub struct CommandSpec {
    pub id: CommandId,
    pub label: &'static str,
    pub shortcut: &'static str,
    pub icon: IconName,
}

const fn c(
    id: CommandId,
    label: &'static str,
    mac: &'static str,
    win: &'static str,
    icon: IconName,
) -> CommandSpec {
    CommandSpec {
        id,
        label,
        shortcut: cmd_shortcut(mac, win),
        icon,
    }
}

pub const COMMANDS: &[CommandSpec] = {
    use CommandId::*;
    use IconName as I;
    &[
        c(NewChat, "New Chat", "Cmd+N", "Ctrl+N", I::Plus),
        c(SearchChats, "Search Chats", "Cmd+K", "Ctrl+K", I::Search),
        c(QuickOpen, "Quick Open File", "Cmd+P", "Ctrl+P", I::FileText),
        c(
            SwitchToEditor,
            "Switch to Editor Mode",
            "Cmd+2",
            "Ctrl+2",
            I::FileText,
        ),
        c(
            SwitchToAgent,
            "Switch to Agent Mode",
            "Cmd+1",
            "Ctrl+1",
            I::Bot,
        ),
        c(
            ToggleSidebar,
            "Toggle Sidebar",
            "Cmd+B",
            "Ctrl+B",
            I::PanelLeft,
        ),
        c(ToggleRightPane, "Toggle Right Pane", "", "", I::PanelRight),
        c(
            ToggleOverview,
            "Toggle Chat Overview",
            "Cmd+Alt+O",
            "Ctrl+Alt+O",
            I::Inbox,
        ),
        c(
            ToggleTerminal,
            "Toggle Terminal",
            "Cmd+J",
            "Ctrl+J",
            I::SquareTerminal,
        ),
        c(FindInChat, "Find in Chat", "Cmd+F", "Ctrl+F", I::Search),
        c(
            OpenProjectFolder,
            "Open Project Folder",
            "",
            "",
            I::FolderOpen,
        ),
        c(
            ToggleTheme,
            "Toggle Theme Dark/Light",
            "Cmd+Shift+L",
            "Ctrl+Shift+L",
            I::Palette,
        ),
        c(
            OpenSettings,
            "Open Settings",
            "Cmd+,",
            "Ctrl+,",
            I::Settings,
        ),
        c(
            RediscoverHarnesses,
            "Rediscover Harnesses",
            "",
            "",
            I::RefreshCw,
        ),
    ]
};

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
    use CommandId::*;
    match cmd {
        OpenProjectFolder => return pick_project_folder(state, cx),
        ToggleTheme => return titlebar::toggle_theme(state, window, cx),
        _ => {}
    }
    let mut upd = |f: fn(&mut WorkbenchState, &mut Context<WorkbenchState>)| state.update(cx, f);
    match cmd {
        NewChat => upd(|s, cx| drop(s.create_projectless_new_chat(cx))),
        SearchChats => upd(|s, cx| {
            s.overlay = Some(ActiveOverlay::ChatSearch);
            cx.notify();
        }),
        QuickOpen => upd(|s, cx| {
            s.overlay = Some(ActiveOverlay::QuickOpen);
            cx.notify();
        }),
        SwitchToAgent => upd(|s, cx| s.set_window_mode(WorkbenchWindowMode::Agent, cx)),
        SwitchToEditor => upd(|s, cx| s.set_window_mode(WorkbenchWindowMode::Editor, cx)),
        ToggleSidebar => upd(|s, cx| {
            s.sidebar_collapsed = !s.sidebar_collapsed;
            cx.notify();
        }),
        ToggleRightPane => upd(|s, cx| {
            if s.window_mode == WorkbenchWindowMode::Agent {
                let next = !s.right_pane_open;
                s.set_right_pane(next, false, cx);
            }
        }),
        ToggleOverview => upd(|s, cx| s.toggle_overview(cx)),
        ToggleTerminal => upd(|s, cx| s.toggle_terminal(cx)),
        FindInChat => upd(|s, cx| {
            if s.window_mode == WorkbenchWindowMode::Agent {
                s.chat_find_open = !s.chat_find_open;
                cx.notify();
            }
        }),
        OpenSettings => upd(|s, cx| s.open_settings(cx)),
        RediscoverHarnesses => {
            upd(|s, cx| s.start_harness_refresh_with_toast("Refreshing harnesses…", cx))
        }
        OpenProjectFolder | ToggleTheme => {}
    }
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
            state.update(cx, |s, cx| {
                match s.runtime.create_project(&folder) {
                    Ok(_) => {
                        s.reload_bootstrap();
                        s.push_toast(format!("Opened {}", folder.display()), false);
                    }
                    Err(err) => s.push_toast(format!("Open project failed: {err}"), true),
                }
                cx.notify();
            });
        });
    })
    .detach();
}

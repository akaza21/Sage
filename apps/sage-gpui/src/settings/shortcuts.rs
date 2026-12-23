//! Keyboard Shortcuts section for `SettingsView` matching `shell::register_keybindings`
//! and `editor::code_tab` bindings.

use gpui::{AnyElement, Context, IntoElement, ParentElement, SharedString, Styled, div, px};
use gpui_component::{ActiveTheme as _, h_flex, v_flex};

use super::SettingsView;
use super::ui::{card_section, divider, linear_card, section_header};
use crate::platform::{TargetPlatform, format_shortcut_for};
use crate::theme::SagePalette;

pub const WORKBENCH_SHORTCUTS: &[(&str, &str)] = &[
    ("Ctrl+1", "Switch to Surface"),
    ("Ctrl+2", "Switch to Agent mode"),
    ("Ctrl+3", "Switch to Editor mode"),
    ("Ctrl+Shift+E", "Toggle Agent / Editor mode"),
    ("Ctrl+B", "Toggle left sidebar"),
    (
        "Ctrl+Alt+B",
        "Toggle right pane, or the chat beside the code",
    ),
    ("Ctrl+N", "New chat"),
    ("Ctrl+K", "Search chats"),
    ("Ctrl+I", "Answer what needs you"),
    ("Ctrl+F", "Find in chat (Agent mode)"),
    ("Ctrl+P", "Quick Open file"),
    ("Ctrl+Shift+P / F1", "Command Palette"),
    ("Ctrl+Alt+O", "Toggle chat Overview"),
    ("Ctrl+` / Ctrl+J", "Toggle integrated terminal"),
    ("Ctrl+Shift+D", "Toggle voice dictation"),
    ("Ctrl+,", "Open Settings"),
    ("Ctrl+Shift+L", "Toggle Dark / Light theme"),
    ("Alt+Left", "Navigate back"),
    ("Alt+Right", "Navigate forward"),
    ("Escape", "Dismiss overlay or Find bar"),
];

pub const EDITOR_SHORTCUTS: &[(&str, &str)] = &[
    ("Ctrl+W / Ctrl+F4", "Close active tab"),
    ("Ctrl+\\", "Open the file on a second side"),
    ("F6", "Go to the other side"),
    (
        "Ctrl+Enter",
        "Open the file on the other side (file tree, search)",
    ),
    ("Ctrl+Alt+Right", "Move the tab to the right side"),
    ("Ctrl+Alt+Left", "Move the tab to the left side"),
    ("Ctrl+Shift+PageDown", "Move the tab forward"),
    ("Ctrl+Shift+PageUp", "Move the tab back"),
    ("Arrows / Enter", "Move in the file tree / open"),
    (
        "Ctrl+X / Ctrl+V",
        "Move a file to another folder (file tree)",
    ),
    ("F2 / Delete", "Rename / delete (file tree)"),
    ("Ctrl+F", "Find in active file"),
    ("Ctrl+H", "Replace in active file"),
    ("F3 / Shift+F3", "Next / previous match"),
    ("Ctrl+Alt+Enter", "Replace all matches or results"),
    ("Ctrl+Shift+F", "Search in files"),
    ("Ctrl+G", "Go to line"),
    ("Ctrl+Shift+O", "Go to symbol"),
    ("Ctrl+S", "Save active file"),
    ("Ctrl+Shift+U", "Toggle the Output tab"),
    ("Alt+F5", "Next change"),
    ("Shift+Alt+F5", "Previous change"),
    ("Escape", "Close Find bar"),
];

pub const TERMINAL_SHORTCUTS: &[(&str, &str)] = &[
    ("Ctrl+Shift+`", "New terminal in the Editor"),
    ("Ctrl+Shift+C", "Copy visible output"),
    ("Ctrl+Shift+V", "Paste clipboard into terminal"),
];

pub const BROWSER_SHORTCUTS: &[(&str, &str)] = &[
    ("Ctrl+T", "New browser tab"),
    ("Ctrl+W / Ctrl+F4", "Close browser tab"),
    ("Ctrl+L / Alt+D / F6", "Focus address bar"),
    ("Ctrl+F", "Find in page"),
    ("Ctrl+Shift+.", "Comment on page element or area"),
    ("Ctrl+Shift+J / F12", "Toggle page console"),
];

pub(super) fn render_shortcuts(
    _view: &SettingsView,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let mono = cx.theme().mono_font_family.clone();

    v_flex()
        .gap(px(24.0))
        .child(section_header(
            "Keyboard Shortcuts",
            "Active global workbench bindings, Code Editor shortcuts, and terminal keys.",
            palette,
        ))
        .child(render_shortcut_table(
            "Global & Agent",
            "Available across the workbench and Agent chat surfaces.",
            WORKBENCH_SHORTCUTS,
            palette,
            &mono,
        ))
        .child(render_shortcut_table(
            "Editor",
            "Active when focused inside an open file or diff tab.",
            EDITOR_SHORTCUTS,
            palette,
            &mono,
        ))
        .child(render_shortcut_table(
            "Browser",
            "Active when focused inside an in-app browser tab.",
            BROWSER_SHORTCUTS,
            palette,
            &mono,
        ))
        .child(render_shortcut_table(
            "Terminal",
            "Clipboard keys inside the integrated terminal dock.",
            TERMINAL_SHORTCUTS,
            palette,
            &mono,
        ))
        .into_any_element()
}

fn render_shortcut_table(
    title: &'static str,
    subtitle: &'static str,
    rows: &[(&'static str, &'static str)],
    palette: SagePalette,
    mono: &SharedString,
) -> AnyElement {
    let mut card = linear_card(palette);
    for (idx, (keys, desc)) in rows.iter().enumerate() {
        if idx > 0 {
            card = card.child(divider(palette));
        }
        card = card.child(
            h_flex()
                .w_full()
                .px(px(16.0))
                .py(px(10.0))
                .items_center()
                .justify_between()
                .gap_3()
                .child(
                    div()
                        .text_size(px(13.0))
                        .text_color(palette.text_primary)
                        .child(*desc),
                )
                .child(
                    div()
                        .px(px(7.0))
                        .py(px(2.5))
                        .rounded(px(5.0))
                        .bg(palette.row_selected)
                        .border_1()
                        .border_color(palette.hairline_strong)
                        .text_size(px(11.5))
                        .font_family(mono.clone())
                        .text_color(palette.text_secondary)
                        .flex_shrink_0()
                        .child(format_shortcut_for(TargetPlatform::CURRENT, keys)),
                ),
        );
    }

    card_section(title, Some(subtitle), card, palette).into_any_element()
}

//! Keyboard Shortcuts section for `SettingsView` matching `shell::register_keybindings`
//! and `editor::code_tab` bindings.

use gpui::{AnyElement, Context, IntoElement, ParentElement, SharedString, Styled, div, px};
use gpui_component::{ActiveTheme as _, h_flex, v_flex};

use super::SettingsView;
use super::ui::{card_section, divider, linear_card, section_header};
use crate::theme::SagePalette;

#[cfg(target_os = "macos")]
pub const WORKBENCH_SHORTCUTS: &[(&str, &str)] = &[
    ("Cmd+1", "Switch to Agent mode"),
    ("Cmd+2", "Switch to Editor mode"),
    ("Cmd+Shift+E", "Toggle Agent / Editor mode"),
    ("Cmd+B / [", "Toggle left sidebar"),
    ("]", "Toggle right pane"),
    ("Cmd+N", "New chat"),
    ("Cmd+K", "Search chats"),
    ("Cmd+F", "Find in chat (Agent mode)"),
    ("Cmd+P", "Quick Open file"),
    ("Cmd+Shift+P", "Command Palette"),
    ("Cmd+Alt+O", "Toggle chat Overview"),
    ("Cmd+` / Cmd+J", "Toggle integrated terminal"),
    ("Cmd+Shift+D", "Toggle voice dictation"),
    ("Cmd+,", "Open Settings"),
    ("Cmd+Shift+L", "Toggle Dark / Light theme"),
    ("Cmd+[", "Navigate back"),
    ("Cmd+]", "Navigate forward"),
    ("Escape", "Dismiss overlay or Find bar"),
];

#[cfg(not(target_os = "macos"))]
pub const WORKBENCH_SHORTCUTS: &[(&str, &str)] = &[
    ("Ctrl+1", "Switch to Agent mode"),
    ("Ctrl+2", "Switch to Editor mode"),
    ("Ctrl+Shift+E", "Toggle Agent / Editor mode"),
    ("Ctrl+B / [", "Toggle left sidebar"),
    ("]", "Toggle right pane"),
    ("Ctrl+N", "New chat"),
    ("Ctrl+K", "Search chats"),
    ("Ctrl+F", "Find in chat (Agent mode)"),
    ("Ctrl+P", "Quick Open file"),
    ("Ctrl+Shift+P", "Command Palette"),
    ("Ctrl+Alt+O", "Toggle chat Overview"),
    ("Ctrl+` / Ctrl+J", "Toggle integrated terminal"),
    ("Ctrl+Shift+D", "Toggle voice dictation"),
    ("Ctrl+,", "Open Settings"),
    ("Ctrl+Shift+L", "Toggle Dark / Light theme"),
    ("Alt+Left", "Navigate back"),
    ("Alt+Right", "Navigate forward"),
    ("Escape", "Dismiss overlay or Find bar"),
];

#[cfg(target_os = "macos")]
pub const EDITOR_SHORTCUTS: &[(&str, &str)] = &[
    ("Cmd+F", "Find in active file"),
    ("Cmd+G", "Go to line"),
    ("Cmd+S", "Save active file"),
    ("Escape", "Close Find bar"),
];

#[cfg(not(target_os = "macos"))]
pub const EDITOR_SHORTCUTS: &[(&str, &str)] = &[
    ("Ctrl+F", "Find in active file"),
    ("Ctrl+G", "Go to line"),
    ("Ctrl+S", "Save active file"),
    ("Escape", "Close Find bar"),
];

#[cfg(target_os = "macos")]
pub const TERMINAL_SHORTCUTS: &[(&str, &str)] = &[
    ("Cmd+C", "Copy visible output"),
    ("Cmd+V", "Paste clipboard into terminal"),
];

#[cfg(not(target_os = "macos"))]
pub const TERMINAL_SHORTCUTS: &[(&str, &str)] = &[
    ("Ctrl+Shift+C", "Copy visible output"),
    ("Ctrl+Shift+V", "Paste clipboard into terminal"),
];

#[cfg(target_os = "macos")]
pub const BROWSER_SHORTCUTS: &[(&str, &str)] = &[
    ("Cmd+T", "New browser tab"),
    ("Cmd+W", "Close browser tab"),
    ("Cmd+L / F6", "Focus address bar"),
    ("Cmd+F", "Find in page"),
    ("Cmd+Shift+.", "Comment on page element or area"),
    ("Cmd+Shift+J / F12", "Toggle page console"),
];

#[cfg(not(target_os = "macos"))]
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
                        .child(*keys),
                ),
        );
    }

    card_section(title, Some(subtitle), card, palette).into_any_element()
}

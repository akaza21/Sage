//! Keyboard Shortcuts section for `SettingsView` matching `shell::register_keybindings`.

use gpui::{
    AnyElement, Context, IntoElement, ParentElement, SharedString, Styled, div,
    prelude::FluentBuilder, px,
};
use gpui_component::{
    ActiveTheme as _, Icon, IconName, Sizable as _, StyledExt as _, h_flex, v_flex,
};

use super::SettingsView;
use super::ui::{section_header, subcard};
use crate::theme::SagePalette;

#[cfg(target_os = "macos")]
const WORKBENCH_SHORTCUTS: &[(&str, &str)] = &[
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
    ("Cmd+`", "Toggle integrated terminal"),
    ("Cmd+,", "Open Settings"),
    ("Cmd+Shift+L", "Toggle Dark / Light theme"),
    ("Cmd+[", "Navigate back"),
    ("Cmd+]", "Navigate forward"),
    ("Escape", "Dismiss overlay or Find bar"),
];

#[cfg(not(target_os = "macos"))]
const WORKBENCH_SHORTCUTS: &[(&str, &str)] = &[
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
    ("Ctrl+`", "Toggle integrated terminal"),
    ("Ctrl+,", "Open Settings"),
    ("Ctrl+Shift+L", "Toggle Dark / Light theme"),
    ("Alt+Left", "Navigate back"),
    ("Alt+Right", "Navigate forward"),
    ("Escape", "Dismiss overlay or Find bar"),
];

#[cfg(target_os = "macos")]
const TERMINAL_SHORTCUTS: &[(&str, &str)] = &[
    ("Cmd+C", "Copy visible output"),
    ("Cmd+V", "Paste clipboard into terminal"),
];

#[cfg(not(target_os = "macos"))]
const TERMINAL_SHORTCUTS: &[(&str, &str)] = &[
    ("Ctrl+Shift+C", "Copy visible output"),
    ("Ctrl+Shift+V", "Paste clipboard into terminal"),
];

pub(super) fn render_shortcuts(
    view: &SettingsView,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let mono = cx.theme().mono_font_family.clone();

    v_flex()
        .gap_4()
        .child(section_header(
            "Shortcuts",
            "Active global workbench bindings and Direct-VT terminal clipboard keys.",
            palette,
        ))
        .child(render_shortcut_table(
            "Workbench",
            WORKBENCH_SHORTCUTS,
            palette,
            &mono,
        ))
        .child(render_shortcut_table(
            "Direct-VT Terminal",
            TERMINAL_SHORTCUTS,
            palette,
            &mono,
        ))
        .child(
            subcard(palette)
                .gap_1()
                .child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .child(
                            Icon::new(IconName::Folder)
                                .small()
                                .text_color(palette.text_muted),
                        )
                        .child(
                            div()
                                .text_xs()
                                .font_semibold()
                                .text_color(palette.text_secondary)
                                .child("Profile Directory"),
                        ),
                )
                .child(
                    div()
                        .text_xs()
                        .font_family(mono)
                        .text_color(palette.text_muted)
                        .child(view.profile_dir.clone()),
                ),
        )
        .into_any_element()
}

fn render_shortcut_table(
    title: &'static str,
    rows: &[(&'static str, &'static str)],
    palette: SagePalette,
    mono: &SharedString,
) -> AnyElement {
    subcard(palette)
        .gap_1()
        .child(
            div()
                .pb_1()
                .text_xs()
                .font_semibold()
                .text_color(palette.text_secondary)
                .child(title),
        )
        .children(rows.iter().enumerate().map(|(idx, (keys, desc))| {
            v_flex()
                .when(idx > 0, |el| {
                    el.pt_1().border_t_1().border_color(palette.hairline)
                })
                .child(
                    h_flex()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .py_1()
                        .child(
                            div()
                                .text_xs()
                                .text_color(palette.text_primary)
                                .child(*desc),
                        )
                        .child(
                            div()
                                .px_2()
                                .py(px(2.0))
                                .rounded(px(6.0))
                                .bg(palette.row_selected)
                                .border_1()
                                .border_color(palette.hairline_strong)
                                .text_xs()
                                .font_family(mono.clone())
                                .text_color(palette.text_primary)
                                .flex_shrink_0()
                                .child(*keys),
                        ),
                )
        }))
        .into_any_element()
}

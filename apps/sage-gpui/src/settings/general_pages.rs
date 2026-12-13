//! Editor, Chats, and Data pages for the 10-page unified `SettingsView`.

use std::collections::BTreeMap;

use gpui::{AnyElement, ClipboardItem, Context, IntoElement, ParentElement, Styled, div};
use gpui_component::{ActiveTheme as _, IconName, StyledExt as _, h_flex, v_flex};
use sage_domain::chat::{AGENT_SIDEBAR_BOUNDS, EDITOR_TOOL_RAIL_BOUNDS, WorkbenchWindowMode};
use sage_workbench_store::EditorValue;
use serde_json::json;

use super::SettingsView;
use super::ui::{
    action_button, divider, meta_kv, section_header, segment_pill, segmented_bar, setting_row,
    subcard, switch_control,
};
use crate::theme::SagePalette;

const FONT_SIZES: &[i64] = &[12, 13, 14, 16];
const TAB_SIZES: &[i64] = &[2, 4, 8];

pub(super) fn render_editor(
    view: &SettingsView,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let settings = &view.editor_settings;
    let font_size = match settings.get("editor.fontSize") {
        Some(EditorValue::Int(v)) => *v,
        _ => 13,
    };
    let tab_size = match settings.get("editor.tabSize") {
        Some(EditorValue::Int(v)) => *v,
        _ => 2,
    };
    let bool_val = |key: &str, def: bool| match settings.get(key) {
        Some(EditorValue::Bool(v)) => *v,
        _ => def,
    };
    let show_status_bar = view.state.read(cx).show_editor_status_bar;

    v_flex()
        .gap_4()
        .child(section_header(
            "Editor",
            "Code editor typography, indentation, wrapping, and status bar preferences.",
            palette,
        ))
        .child(
            subcard(palette)
                .gap_3()
                .child(setting_row(
                    "Font Size",
                    "Code editor font size in pixels (persisted in SQLite).",
                    palette,
                    segmented_bar(palette).children(FONT_SIZES.iter().copied().map(|sz| {
                        segment_pill(
                            format!("ed-font-{sz}"),
                            format!("{sz}px"),
                            None,
                            font_size == sz,
                            palette,
                            cx.listener(move |this, _, _, cx| {
                                this.set_editor_int("editor.fontSize", sz, cx);
                            }),
                        )
                    })),
                ))
                .child(divider(palette))
                .child(setting_row(
                    "Tab Size",
                    "Spaces per indentation level.",
                    palette,
                    segmented_bar(palette).children(TAB_SIZES.iter().copied().map(|sz| {
                        segment_pill(
                            format!("ed-tab-{sz}"),
                            format!("{sz}"),
                            None,
                            tab_size == sz,
                            palette,
                            cx.listener(move |this, _, _, cx| {
                                this.set_editor_int("editor.tabSize", sz, cx);
                            }),
                        )
                    })),
                ))
                .child(divider(palette))
                .child(editor_bool_row(
                    "Word Wrap",
                    "Wrap long lines to fit the editor viewport.",
                    "editor.wordWrap",
                    bool_val("editor.wordWrap", false),
                    palette,
                    cx,
                ))
                .child(divider(palette))
                .child(editor_bool_row(
                    "Line Numbers",
                    "Display line numbers in the editor gutter.",
                    "editor.lineNumbers",
                    bool_val("editor.lineNumbers", true),
                    palette,
                    cx,
                ))
                .child(divider(palette))
                .child(editor_bool_row(
                    "Insert Spaces",
                    "Insert spaces instead of tab characters on Tab.",
                    "editor.insertSpaces",
                    bool_val("editor.insertSpaces", true),
                    palette,
                    cx,
                ))
                .child(divider(palette))
                .child(editor_bool_row(
                    "Indent Guides",
                    "Display subtle vertical guides for indentation levels.",
                    "editor.indentGuides",
                    bool_val("editor.indentGuides", true),
                    palette,
                    cx,
                ))
                .child(divider(palette))
                .child(setting_row(
                    "Editor Status Bar",
                    "Show branch, cursor position, and encoding in the 22px Editor footer.",
                    palette,
                    switch_control(
                        "editor-status-bar-switch",
                        show_status_bar,
                        palette,
                        cx.listener(move |this, _, _, cx| {
                            this.state.update(cx, |s, cx| {
                                s.set_show_editor_status_bar(!show_status_bar, cx);
                            });
                        }),
                    ),
                )),
        )
        .into_any_element()
}

fn editor_bool_row(
    title: &'static str,
    desc: &'static str,
    key: &'static str,
    checked: bool,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
) -> impl IntoElement {
    setting_row(
        title,
        desc,
        palette,
        switch_control(
            key,
            checked,
            palette,
            cx.listener(move |this, _, _, cx| {
                this.set_editor_bool(key, !checked, cx);
            }),
        ),
    )
}

pub(super) fn render_chats(
    view: &SettingsView,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let (show_timestamps, show_badges, auto_pin) = {
        let s = view.state.read(cx);
        (
            s.sidebar_show_timestamps,
            s.sidebar_show_badges,
            s.sidebar_auto_pin,
        )
    };
    let titles_on = view.title_prefs.enabled;

    v_flex()
        .gap_4()
        .child(section_header(
            "Chats",
            "Automatic chat titles and Agent sidebar display behavior.",
            palette,
        ))
        .child(subcard(palette).child(setting_row(
            "Auto-Generate Chat Titles",
            "Summarize new conversations into concise sidebar titles automatically.",
            palette,
            switch_control(
                "chats-auto-titles",
                titles_on,
                palette,
                cx.listener(move |this, _, _, cx| {
                    this.set_title_enabled(!titles_on, cx);
                }),
            ),
        )))
        .child(
            subcard(palette)
                .gap_3()
                .child(setting_row(
                    "Sidebar Timestamps",
                    "Show relative last-updated timestamps on Agent sidebar chat rows.",
                    palette,
                    switch_control(
                        "chats-sidebar-timestamps",
                        show_timestamps,
                        palette,
                        cx.listener(|this, _, _, cx| {
                            this.state.update(cx, |s, cx| {
                                s.sidebar_show_timestamps = !s.sidebar_show_timestamps;
                                s.persist_agent_rail_view();
                                cx.notify();
                            });
                        }),
                    ),
                ))
                .child(divider(palette))
                .child(setting_row(
                    "Sidebar Status Badges",
                    "Show running, approval, and unread status indicators on chat rows.",
                    palette,
                    switch_control(
                        "chats-sidebar-badges",
                        show_badges,
                        palette,
                        cx.listener(|this, _, _, cx| {
                            this.state.update(cx, |s, cx| {
                                s.sidebar_show_badges = !s.sidebar_show_badges;
                                s.persist_agent_rail_view();
                                cx.notify();
                            });
                        }),
                    ),
                ))
                .child(divider(palette))
                .child(setting_row(
                    "Auto-Pin Active Chats",
                    "Automatically pin chats to the top of the sidebar when you send a message.",
                    palette,
                    switch_control(
                        "chats-sidebar-auto-pin",
                        auto_pin,
                        palette,
                        cx.listener(|this, _, _, cx| {
                            this.state.update(cx, |s, cx| {
                                s.sidebar_auto_pin = !s.sidebar_auto_pin;
                                s.persist_agent_rail_view();
                                cx.notify();
                            });
                        }),
                    ),
                )),
        )
        .into_any_element()
}

pub(super) fn render_data(
    view: &SettingsView,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let mono = cx.theme().mono_font_family.clone();
    let profile_dir = view.profile_dir.clone();
    let copy_dir = profile_dir.clone();
    let profile_path = std::path::Path::new(&profile_dir);
    let db_path = profile_path.join("sage.db").display().to_string();
    let settings_db = profile_path.join("settings.db").display().to_string();

    v_flex()
        .gap_4()
        .child(section_header(
            "Data",
            "Local SQLite durable truth storage and persisted workbench layout.",
            palette,
        ))
        .child(
            subcard(palette)
                .gap_2p5()
                .child(
                    h_flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .text_sm()
                                .font_semibold()
                                .text_color(palette.text_primary)
                                .child("Profile Storage"),
                        )
                        .child(action_button(
                            "data-copy-profile",
                            "Copy path",
                            IconName::Copy,
                            false,
                            palette,
                            cx.listener(move |this, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(copy_dir.clone()));
                                this.push_pw_toast("Copied profile directory path.", false, cx);
                            }),
                        )),
                )
                .child(divider(palette))
                .child(meta_kv("Profile Directory", profile_dir, palette, &mono))
                .child(meta_kv("Workbench DB", db_path, palette, &mono))
                .child(meta_kv("Settings DB", settings_db, palette, &mono)),
        )
        .child(subcard(palette).child(setting_row(
            "Reset Workbench Layout",
            "Restore default sidebar widths, right pane state, and Agent view mode.",
            palette,
            action_button(
                "data-reset-layout",
                "Reset layout",
                IconName::Undo2,
                false,
                palette,
                cx.listener(|this, _, _, cx| this.reset_workbench_layout(cx)),
            ),
        )))
        .into_any_element()
}

impl SettingsView {
    pub(super) fn set_editor_int(&mut self, key: &str, value: i64, cx: &mut Context<Self>) {
        let mut patch = BTreeMap::new();
        patch.insert(key.to_owned(), json!(value));
        self.apply_editor_patch(patch, cx);
    }

    pub(super) fn set_editor_bool(&mut self, key: &str, value: bool, cx: &mut Context<Self>) {
        let mut patch = BTreeMap::new();
        patch.insert(key.to_owned(), json!(value));
        self.apply_editor_patch(patch, cx);
    }

    fn apply_editor_patch(
        &mut self,
        patch: BTreeMap<String, serde_json::Value>,
        cx: &mut Context<Self>,
    ) {
        let runtime = self.state.read(cx).runtime.clone();
        match runtime.settings().set_editor_settings(&patch) {
            Ok(updated) => {
                self.editor_settings = updated.clone();
                self.state.update(cx, |s, cx| {
                    s.editor_settings = updated;
                    s.editor_settings_revision = s.editor_settings_revision.wrapping_add(1);
                    cx.notify();
                });
                cx.notify();
            }
            Err(err) => self.push_pw_toast(format!("Editor setting failed: {err}"), true, cx),
        }
    }

    pub(super) fn set_title_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        let mut next = self.title_prefs.clone();
        next.enabled = enabled;
        let runtime = self.state.read(cx).runtime.clone();
        match runtime.settings().set_title_preferences(next) {
            Ok(saved) => {
                self.title_prefs = saved;
                cx.notify();
            }
            Err(err) => {
                self.push_pw_toast(format!("Failed to save title setting: {err}"), true, cx)
            }
        }
    }

    pub(super) fn reset_workbench_layout(&mut self, cx: &mut Context<Self>) {
        self.state.update(cx, |s, cx| {
            s.agent_sidebar_width = f32::from(AGENT_SIDEBAR_BOUNDS.1);
            s.editor_tool_rail_width = f32::from(EDITOR_TOOL_RAIL_BOUNDS.1);
            s.agent_right_pane_width = None;
            s.set_right_pane(false, false, cx);
            s.set_window_mode(WorkbenchWindowMode::Agent, cx);
            s.persist_layout();
            cx.notify();
        });
        self.push_pw_toast("Workbench layout reset to defaults.", false, cx);
    }
}

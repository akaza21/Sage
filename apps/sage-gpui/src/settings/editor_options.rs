//! Editor page (persisted typography, indentation, display, files & terminal preferences).

use std::collections::BTreeMap;

use gpui::{Context, Entity, IntoElement, ParentElement, Render, Styled, Subscription, Window, px};
use gpui_component::v_flex;
use sage_workbench_store::{EditorSettings, EditorValue};

use super::editor_choices::{
    AUTO_SAVE_MODES, DISPLAY_BOOLS, EDITING_BOOLS, FILE_BOOLS, FONT_FAMILIES, FONT_SIZES,
    LINE_HEIGHTS, TAB_SIZES, TERMINAL_FONT_SIZES,
};
use super::ui::{
    SegmentSize, card_section, divider, linear_card, section_header, segment_pill, segmented_bar,
    setting_row, switch_control,
};
use crate::state::WorkbenchState;
use crate::theme::SagePalette;
use crate::ui::toast;

/// Code-editing options, shown on Settings' Editor page and in Editor's own Settings tab.
pub(super) struct EditorOptions {
    state: Entity<WorkbenchState>,
    shown_revision: u64,
    _state_sub: Subscription,
}

impl EditorOptions {
    pub(super) fn new(state: Entity<WorkbenchState>, cx: &mut Context<Self>) -> Self {
        let _state_sub = cx.observe(&state, |this, state, cx| {
            let revision = state.read(cx).editor_settings_revision;
            if this.shown_revision != revision {
                this.shown_revision = revision;
                cx.notify();
            }
        });
        Self {
            shown_revision: state.read(cx).editor_settings_revision,
            state,
            _state_sub,
        }
    }

    fn save(&mut self, key: &str, value: serde_json::Value, cx: &mut Context<Self>) {
        let patch = BTreeMap::from([(key.to_owned(), value)]);
        let saved = self
            .state
            .read(cx)
            .runtime
            .settings()
            .set_editor_settings(&patch);
        match saved {
            Ok(updated) => self.state.update(cx, |s, cx| {
                s.editor_settings = updated;
                s.editor_settings_revision = s.editor_settings_revision.wrapping_add(1);
                cx.notify();
            }),
            Err(err) => toast(
                &self.state,
                format!("Editor setting failed: {err}"),
                true,
                cx,
            ),
        }
    }
}

impl Render for EditorOptions {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let snap = self.state.read(cx);
        let (palette, show_status_bar) = (snap.palette(), snap.show_editor_status_bar);
        render_options(&snap.editor_settings.clone(), show_status_bar, palette, cx)
    }
}

fn render_options(
    settings: &EditorSettings,
    show_status_bar: bool,
    palette: SagePalette,
    cx: &mut Context<EditorOptions>,
) -> impl IntoElement + use<> {
    let int_val = |key: &str, def: i64| match settings.get(key) {
        Some(EditorValue::Int(v)) => *v,
        _ => def,
    };
    let text_val = |key: &str, def: &'static str| match settings.get(key) {
        Some(EditorValue::Text(v)) => *v,
        _ => def,
    };
    let bool_val = |key: &str, def: bool| match settings.get(key) {
        Some(EditorValue::Bool(v)) => *v,
        _ => def,
    };

    let mut typography_card = linear_card(palette)
        .child(editor_int_row(
            IntRowSpec {
                title: "Font Size",
                desc: "Code editor monospace font size in pixels.",
                key: "editor.fontSize",
                id_prefix: "ed-font",
                choices: FONT_SIZES,
                suffix: "px",
            },
            int_val("editor.fontSize", 13),
            palette,
            cx,
        ))
        .child(divider(palette))
        .child(editor_choice_row(
            ChoiceRowSpec {
                title: "Font Family",
                desc: "Monospace font stack for code buffers and diffs.",
                key: "editor.fontFamily",
                id_prefix: "ed-ff",
                choices: FONT_FAMILIES,
            },
            text_val("editor.fontFamily", "system"),
            palette,
            cx,
        ))
        .child(divider(palette))
        .child(editor_choice_row(
            ChoiceRowSpec {
                title: "Line Height",
                desc: "Vertical spacing multiplier between code lines.",
                key: "editor.lineHeight",
                id_prefix: "ed-lh",
                choices: LINE_HEIGHTS,
            },
            text_val("editor.lineHeight", "1.65"),
            palette,
            cx,
        ));
    for (title, desc, key, def) in DISPLAY_BOOLS {
        typography_card = typography_card
            .child(divider(palette))
            .child(editor_bool_row(
                title,
                desc,
                key,
                bool_val(key, *def),
                palette,
                cx,
            ));
    }
    typography_card = typography_card.child(divider(palette)).child(setting_row(
        "Editor Status Bar",
        "Show branch, cursor position, and encoding in the Editor status bar.",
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
    ));

    let mut editing_card = linear_card(palette).child(editor_int_row(
        IntRowSpec {
            title: "Tab Size",
            desc: "Spaces per indentation level.",
            key: "editor.tabSize",
            id_prefix: "ed-tab",
            choices: TAB_SIZES,
            suffix: "",
        },
        int_val("editor.tabSize", 2),
        palette,
        cx,
    ));
    for (title, desc, key, def) in EDITING_BOOLS {
        editing_card = editing_card.child(divider(palette)).child(editor_bool_row(
            title,
            desc,
            key,
            bool_val(key, *def),
            palette,
            cx,
        ));
    }

    let mut files_card = linear_card(palette).child(editor_choice_row(
        ChoiceRowSpec {
            title: "Auto Save",
            desc: "Automatically save dirty files after a short typing pause.",
            key: "files.autoSave",
            id_prefix: "ed-autosave",
            choices: AUTO_SAVE_MODES,
        },
        text_val("files.autoSave", "off"),
        palette,
        cx,
    ));
    for (title, desc, key, def) in FILE_BOOLS {
        files_card = files_card.child(divider(palette)).child(editor_bool_row(
            title,
            desc,
            key,
            bool_val(key, *def),
            palette,
            cx,
        ));
    }
    files_card = files_card
        .child(divider(palette))
        .child(editor_int_row(
            IntRowSpec {
                title: "Terminal Font Size",
                desc: "Integrated terminal font size in pixels.",
                key: "terminal.fontSize",
                id_prefix: "term-font",
                choices: TERMINAL_FONT_SIZES,
                suffix: "px",
            },
            int_val("terminal.fontSize", 12),
            palette,
            cx,
        ))
        .child(divider(palette))
        .child(editor_choice_row(
            ChoiceRowSpec {
                title: "Terminal Shell",
                desc: "Default shell launched for new terminal tabs.",
                key: "terminal.shell",
                id_prefix: "term-shell",
                choices: &[
                    ("auto", "Auto"),
                    ("powershell", "PowerShell"),
                    ("pwsh", "PowerShell 7"),
                    ("cmd", "Command Prompt"),
                ],
            },
            text_val("terminal.shell", "auto"),
            palette,
            cx,
        ));

    v_flex()
        .gap(px(24.0))
        .child(section_header(
            "Editor",
            "Code editor typography, indentation, whitespace, save behavior, and status bar preferences.",
            palette,
        ))
        .child(card_section(
            "Typography & Display",
            Some("Font rendering, line gutters, wrapping, and status bar visibility."),
            typography_card,
            palette,
        ))
        .child(card_section(
            "Indentation & Editing",
            Some("Tabs, guides, bracket matching, code folding, and Git gutter markers."),
            editing_card,
            palette,
        ))
        .child(card_section(
            "Files & Terminal",
            Some("Auto-save behavior, whitespace normalization, and terminal preferences."),
            files_card,
            palette,
        ))
}

struct IntRowSpec {
    title: &'static str,
    desc: &'static str,
    key: &'static str,
    id_prefix: &'static str,
    choices: &'static [i64],
    suffix: &'static str,
}

struct ChoiceRowSpec {
    title: &'static str,
    desc: &'static str,
    key: &'static str,
    id_prefix: &'static str,
    choices: &'static [(&'static str, &'static str)],
}

fn editor_int_row(
    spec: IntRowSpec,
    current: i64,
    palette: SagePalette,
    cx: &mut Context<EditorOptions>,
) -> impl IntoElement {
    let IntRowSpec {
        title,
        desc,
        key,
        id_prefix,
        choices,
        suffix,
    } = spec;
    setting_row(
        title,
        desc,
        palette,
        segmented_bar(palette).children(choices.iter().copied().map(|val| {
            segment_pill(
                format!("{id_prefix}-{val}"),
                format!("{val}{suffix}"),
                None,
                current == val,
                SegmentSize::Regular,
                palette,
                cx.listener(move |this, _, _, cx| this.save(key, val.into(), cx)),
            )
        })),
    )
}

fn editor_choice_row(
    spec: ChoiceRowSpec,
    current: &'static str,
    palette: SagePalette,
    cx: &mut Context<EditorOptions>,
) -> impl IntoElement {
    let ChoiceRowSpec {
        title,
        desc,
        key,
        id_prefix,
        choices,
    } = spec;
    setting_row(
        title,
        desc,
        palette,
        segmented_bar(palette).children(choices.iter().copied().map(|(val, label)| {
            segment_pill(
                format!("{id_prefix}-{val}"),
                label,
                None,
                current == val,
                SegmentSize::Regular,
                palette,
                cx.listener(move |this, _, _, cx| this.save(key, val.into(), cx)),
            )
        })),
    )
}

fn editor_bool_row(
    title: &'static str,
    desc: &'static str,
    key: &'static str,
    checked: bool,
    palette: SagePalette,
    cx: &mut Context<EditorOptions>,
) -> impl IntoElement {
    setting_row(
        title,
        desc,
        palette,
        switch_control(
            key,
            checked,
            palette,
            cx.listener(move |this, _, _, cx| this.save(key, (!checked).into(), cx)),
        ),
    )
}

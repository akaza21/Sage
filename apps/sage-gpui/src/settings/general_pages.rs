//! Editor page (persisted typography, indentation, display, files & terminal preferences).

use gpui::{AnyElement, Context, IntoElement, ParentElement, Styled, px};
use gpui_component::v_flex;
use sage_workbench_store::EditorValue;

use super::SettingsView;
use super::ui::{
    SegmentSize, card_section, divider, linear_card, section_header, segment_pill, segmented_bar,
    setting_row, switch_control,
};
use crate::theme::SagePalette;

const FONT_SIZES: &[i64] = &[12, 13, 14, 16];
const TERMINAL_FONT_SIZES: &[i64] = &[11, 12, 13, 14, 16];
const TAB_SIZES: &[i64] = &[2, 4, 8];
const LINE_HEIGHTS: &[(&str, &str)] = &[
    ("1.35", "1.35"),
    ("1.5", "1.5"),
    ("1.65", "1.65"),
    ("1.8", "1.8"),
];
const FONT_FAMILIES: &[(&str, &str)] = &[
    ("system", "System"),
    ("cascadiaCode", "Cascadia"),
    ("jetbrainsMono", "JetBrains"),
    ("firaCode", "Fira Code"),
];
const AUTO_SAVE_MODES: &[(&str, &str)] = &[("off", "Off"), ("afterDelay", "After Delay")];

const DISPLAY_BOOLS: &[(&str, &str, &str, bool)] = &[
    (
        "Word Wrap",
        "Wrap long lines to fit the editor viewport.",
        "editor.wordWrap",
        false,
    ),
    (
        "Line Numbers",
        "Display line numbers in the editor gutter.",
        "editor.lineNumbers",
        true,
    ),
    (
        "Highlight Active Line",
        "Highlight the current cursor line across the buffer.",
        "editor.highlightActiveLine",
        true,
    ),
    (
        "Render Whitespace",
        "Show subtle dots and arrows for spaces and tabs.",
        "editor.renderWhitespace",
        false,
    ),
];

const EDITING_BOOLS: &[(&str, &str, &str, bool)] = &[
    (
        "Insert Spaces",
        "Insert spaces instead of tab characters on Tab.",
        "editor.insertSpaces",
        true,
    ),
    (
        "Indent Guides",
        "Display subtle vertical guides for indentation levels.",
        "editor.indentGuides",
        true,
    ),
    (
        "Match & Auto-Close Brackets",
        "Highlight matching brackets and auto-close pairs while typing.",
        "editor.autoClosingBrackets",
        true,
    ),
    (
        "Code Folding",
        "Enable collapsible fold regions in the gutter.",
        "editor.folding",
        true,
    ),
    (
        "Git Gutter",
        "Show added, modified, and deleted line markers in the gutter.",
        "editor.gitGutter",
        true,
    ),
];

const FILE_BOOLS: &[(&str, &str, &str, bool)] = &[
    (
        "Trim Trailing Whitespace",
        "Strip trailing spaces from modified lines when saving files.",
        "files.trimTrailingWhitespace",
        false,
    ),
    (
        "Insert Final Newline",
        "Ensure saved text files end with a trailing newline.",
        "files.insertFinalNewline",
        false,
    ),
];

pub(super) fn render_editor(
    view: &SettingsView,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let settings = &view.editor_settings;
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
    let show_status_bar = view.state.read(cx).show_editor_status_bar;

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
        .into_any_element()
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
    cx: &mut Context<SettingsView>,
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
                cx.listener(move |this, _, _, cx| this.set_editor_int(key, val, cx)),
            )
        })),
    )
}

fn editor_choice_row(
    spec: ChoiceRowSpec,
    current: &'static str,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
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
                cx.listener(move |this, _, _, cx| this.set_editor_text(key, val, cx)),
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
            cx.listener(move |this, _, _, cx| this.set_editor_bool(key, !checked, cx)),
        ),
    )
}

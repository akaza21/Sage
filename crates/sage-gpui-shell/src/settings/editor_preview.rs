//! Live code preview card rendered beside the Editor font & spacing options so font family,
//! font size, line height, tab size, indentation, line numbers, whitespace, indent guides,
//! active line highlight, and word wrap preview immediately.

use gpui::{
    Div, InteractiveElement as _, ParentElement as _, SharedString, Styled as _, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{StyledExt as _, h_flex, v_flex};
use sage_workbench_store::{EditorSettings, EditorValue};

use super::ui_metrics::{linear_card, muted_text};
use sage_gpui_core::theme::{MONO_FONT_FAMILY, SagePalette, ui_px};
use sage_gpui_core::ui::words;

#[derive(Debug, Clone, PartialEq)]
pub(super) struct PreviewStyle {
    pub font_family: SharedString,
    pub font_label: &'static str,
    pub font_size: f32,
    pub line_height_mult: f32,
    pub tab_size: usize,
    pub insert_spaces: bool,
    pub word_wrap: bool,
    pub line_numbers: &'static str,
    pub highlight_active_line: bool,
    pub render_whitespace: bool,
    pub indent_guides: bool,
}

impl PreviewStyle {
    pub(super) fn from_settings(settings: &EditorSettings, system_mono: &SharedString) -> Self {
        let font_size = match settings.get("editor.fontSize") {
            Some(EditorValue::Int(n)) => (*n as f32).clamp(11.0, 20.0),
            _ => 13.0,
        };
        let (font_family, font_label) = match settings.get("editor.fontFamily") {
            Some(EditorValue::Text("cascadiaCode")) => {
                (SharedString::from("Cascadia Code"), "Cascadia Code")
            }
            Some(EditorValue::Text("consolas")) => (SharedString::from("Consolas"), "Consolas"),
            Some(EditorValue::Text("jetbrainsMono")) => {
                (SharedString::from("JetBrains Mono"), "JetBrains Mono")
            }
            Some(EditorValue::Text("firaCode")) => (SharedString::from("Fira Code"), "Fira Code"),
            _ => {
                let fallback = if system_mono.is_empty() {
                    SharedString::from(MONO_FONT_FAMILY)
                } else {
                    system_mono.clone()
                };
                (fallback, "System")
            }
        };
        let line_height_mult = match settings.get("editor.lineHeight") {
            Some(EditorValue::Text(s)) => s.parse::<f32>().unwrap_or(1.5).clamp(1.2, 2.0),
            _ => 1.5,
        };
        let tab_size = match settings.get("editor.tabSize") {
            Some(EditorValue::Int(n)) => (*n as usize).clamp(2, 8),
            _ => 4,
        };
        let bool_of = |key: &str, default: bool| match settings.get(key) {
            Some(EditorValue::Bool(v)) => *v,
            _ => default,
        };
        let line_numbers = match settings.get("editor.lineNumbers") {
            Some(EditorValue::Text(v)) => *v,
            _ => "on",
        };
        Self {
            font_family,
            font_label,
            font_size,
            line_height_mult,
            tab_size,
            insert_spaces: bool_of("editor.insertSpaces", true),
            word_wrap: bool_of("editor.wordWrap", false),
            line_numbers,
            highlight_active_line: bool_of("editor.highlightActiveLine", true),
            render_whitespace: bool_of("editor.renderWhitespace", false),
            indent_guides: bool_of("editor.indentGuides", true),
        }
    }

    pub(super) fn summary_caption(&self) -> String {
        let indent = if self.insert_spaces {
            format!("{} spaces", self.tab_size)
        } else {
            format!("Tab {}", self.tab_size)
        };
        format!(
            "{} · {}px · {:.2}× · {indent}",
            self.font_label, self.font_size as i32, self.line_height_mult
        )
    }
}

pub(super) fn render_live_code_preview(
    settings: &EditorSettings,
    system_mono: &SharedString,
    palette: SagePalette,
) -> Div {
    let style = PreviewStyle::from_settings(settings, system_mono);
    let line_h = (style.font_size * style.line_height_mult).round();
    let active_line = 2usize; // 0-indexed (line 3)
    let indent_unit = if style.render_whitespace {
        if style.insert_spaces {
            "·".repeat(style.tab_size)
        } else {
            format!("→{}", " ".repeat(style.tab_size.saturating_sub(1)))
        }
    } else {
        " ".repeat(style.tab_size)
    };

    let kw = palette.accent_text;
    let fn_color = if palette.is_dark {
        palette.brand_claude
    } else {
        palette.accent
    };
    let str_color = palette.success;
    let comment_color = palette.text_muted;
    let code_color = palette.text_body;

    let lines: [(usize, Vec<(String, gpui::Hsla)>); 5] = [
        (
            0,
            vec![
                ("pub fn ".to_owned(), kw),
                ("plan_review".to_owned(), fn_color),
                ("(files: usize) -> &str {".to_owned(), code_color),
            ],
        ),
        (
            1,
            vec![(
                "// Preview updates live as you adjust font size, spacing, wrap, and guides."
                    .to_owned(),
                comment_color,
            )],
        ),
        (
            1,
            vec![
                ("let ".to_owned(), kw),
                ("label = ".to_owned(), code_color),
                ("if ".to_owned(), kw),
                ("files > 0 { ".to_owned(), code_color),
                ("\"Ready for review\"".to_owned(), str_color),
                (" } ".to_owned(), code_color),
                ("else ".to_owned(), kw),
                ("{ ".to_owned(), code_color),
                ("\"Clean\"".to_owned(), str_color),
                (" };".to_owned(), code_color),
            ],
        ),
        (1, vec![("label".to_owned(), code_color)]),
        (0, vec![("}".to_owned(), code_color)]),
    ];

    let rendered_lines = lines.into_iter().enumerate().map(|(idx, (depth, tokens))| {
        let is_active = idx == active_line;
        let line_num = match style.line_numbers {
            "off" => None,
            "relative" => {
                let n = if is_active {
                    idx + 1
                } else {
                    idx.abs_diff(active_line)
                };
                Some(n.to_string())
            }
            _ => Some((idx + 1).to_string()),
        };

        let mut code_row = h_flex()
            .flex_1()
            .min_w_0()
            .items_start()
            .when(style.word_wrap, |row| row.flex_wrap())
            .when(!style.word_wrap, |row| row.overflow_hidden());

        if depth > 0 {
            let mut indent_el = div()
                .flex_shrink_0()
                .text_color(palette.text_dim)
                .child(indent_unit.clone());
            if style.indent_guides {
                indent_el = indent_el.border_l_1().border_color(palette.hairline_strong);
            }
            code_row = code_row.child(indent_el);
        }
        for (text, color) in tokens {
            let seg = div()
                .text_color(color)
                .when(!style.word_wrap, |d| d.whitespace_nowrap())
                .child(text);
            code_row = code_row.child(seg);
        }

        h_flex()
            .w_full()
            .min_h(px(line_h))
            .px(px(10.0))
            .gap(px(10.0))
            .items_start()
            .when(is_active && style.highlight_active_line, |row| {
                row.bg(palette.row_selected.opacity(0.75))
            })
            .when_some(line_num, |row, num| {
                row.child(
                    div()
                        .w(px(20.0))
                        .flex_shrink_0()
                        .text_right()
                        .text_color(if is_active {
                            palette.text_secondary
                        } else {
                            palette.text_dim
                        })
                        .child(num),
                )
            })
            .child(code_row)
    });

    linear_card(palette)
        .debug_selector(|| "editor-live-code-preview".to_owned())
        .child(
            h_flex()
                .w_full()
                .px(px(12.0))
                .py(px(8.0))
                .justify_between()
                .gap(px(8.0))
                .border_b_1()
                .border_color(palette.hairline)
                .child(words(11.5, palette.text_secondary, "Live preview").font_medium())
                .child(
                    muted_text(px(11.0), style.summary_caption(), palette)
                        .font_family(style.font_family.clone())
                        .truncate(),
                ),
        )
        .child(
            v_flex()
                .w_full()
                .py(px(8.0))
                .bg(palette.card)
                .font_family(style.font_family)
                .text_size(px(style.font_size))
                .line_height(px(line_h))
                .children(rendered_lines),
        )
        .child(
            h_flex()
                .w_full()
                .px(px(12.0))
                .py(px(6.0))
                .border_t_1()
                .border_color(palette.hairline)
                .justify_between()
                .child(
                    words(
                        11.0,
                        palette.text_muted,
                        if style.word_wrap {
                            "Word wrap: On"
                        } else {
                            "Word wrap: Off"
                        },
                    )
                    .text_size(ui_px(11.0)),
                )
                .child(
                    words(
                        11.0,
                        palette.text_muted,
                        if style.indent_guides {
                            "Guides: On"
                        } else {
                            "Guides: Off"
                        },
                    )
                    .text_size(ui_px(11.0)),
                ),
        )
}

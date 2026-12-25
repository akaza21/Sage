//! Read-only syntax-highlighted Code artifact viewer with language pill, line numbers,
//! virtualized scrolling, Copy, and Export.

use gpui::{
    AnyElement, App, Entity, FontWeight, IntoElement, ParentElement as _, RenderOnce, SharedString,
    Styled as _, ViewElement, Window, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{IconName, Sizable as _, h_flex, v_flex};

use super::super::export::{export_raw_bytes, sanitize_filename_stem};
use super::super::highlight::{
    highlighted_code, normalize_code_language, render_highlighted_code_list,
};
use crate::state::WorkbenchState;
use crate::theme::SagePalette;
use crate::ui::ghost_icon_button;
use crate::ui::{copy_and_toast, words};

struct CodeViewerView {
    id: String,
    title: String,
    source: String,
    language: String,
    max_height_px: Option<f32>,
    state: Entity<WorkbenchState>,
    palette: SagePalette,
}

impl RenderOnce for CodeViewerView {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let p = self.palette;
        let id = self.id;
        let lang = normalize_code_language(&self.language);
        let display_lang = if self.language.trim().is_empty() {
            "text".to_owned()
        } else {
            self.language.trim().to_ascii_lowercase()
        };
        let code = highlighted_code(&id, &self.source, lang, window, cx);

        let line_count = code.lines.len();
        let line_badge = if code.truncated {
            format!("{line_count}+ lines")
        } else if line_count == 1 {
            "1 line".to_owned()
        } else {
            format!("{line_count} lines")
        };
        let (copy_src, copy_wb) = (self.source.clone(), self.state.clone());
        let (exp_src, exp_title, exp_wb) = (self.source, self.title, self.state);
        let exp_ext = file_ext_for_lang(lang);

        let header = h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .px(px(10.0))
            .py(px(6.0))
            .bg(p.subcard)
            .border_b_1()
            .border_color(p.hairline)
            .child(
                h_flex()
                    .gap(px(6.0))
                    .items_center()
                    .min_w_0()
                    .child(
                        words(10.5, p.accent_text, display_lang)
                            .px(px(6.0))
                            .py(px(1.0))
                            .rounded(px(4.0))
                            .bg(p.row_selected)
                            .font_weight(FontWeight::SEMIBOLD),
                    )
                    .child(words(11.0, p.text_muted, line_badge)),
            )
            .child(
                h_flex()
                    .gap(px(4.0))
                    .items_center()
                    .flex_shrink_0()
                    .child(
                        ghost_icon_button(format!("{id}-code-copy"), IconName::Copy, "Copy code")
                            .on_click(move |_, _, cx| {
                                copy_and_toast(&copy_wb, copy_src.clone(), "Copied code", cx);
                            }),
                    )
                    .child(
                        Button::new(SharedString::from(format!("{id}-code-exp")))
                            .xsmall()
                            .ghost()
                            .label("Export")
                            .tooltip("Export source file")
                            .on_click(move |_, window, cx| {
                                let name =
                                    format!("{}.{exp_ext}", sanitize_filename_stem(&exp_title));
                                export_raw_bytes(
                                    exp_src.as_bytes().to_vec(),
                                    &name,
                                    "code",
                                    exp_wb.clone(),
                                    window,
                                    cx,
                                );
                            }),
                    ),
            );

        let list = render_highlighted_code_list(id, &code, self.max_height_px, p);
        v_flex()
            .w_full()
            .rounded(px(10.0))
            .bg(p.card)
            .border_1()
            .border_color(p.hairline)
            .overflow_hidden()
            .child(header)
            .child(list)
    }
}

fn file_ext_for_lang(lang: &str) -> &'static str {
    match lang {
        "rust" => "rs",
        "typescript" => "ts",
        "tsx" => "tsx",
        "javascript" => "js",
        "jsx" => "jsx",
        "python" => "py",
        "json" => "json",
        "html" => "html",
        "css" => "css",
        "markdown" => "md",
        "bash" => "sh",
        "sql" => "sql",
        "toml" => "toml",
        "yaml" => "yaml",
        "go" => "go",
        "c" => "c",
        "cpp" => "cpp",
        "java" => "java",
        "diff" => "diff",
        _ => "txt",
    }
}

/// Renders a read-only syntax-highlighted Code viewer with line numbers and Copy/Export.
pub fn render_code_viewer(
    id: impl Into<String>,
    title: impl Into<String>,
    source: &str,
    language: &str,
    max_height_px: Option<f32>,
    state: Entity<WorkbenchState>,
    p: &SagePalette,
) -> AnyElement {
    ViewElement::new(CodeViewerView {
        id: id.into(),
        title: title.into(),
        source: source.to_owned(),
        language: language.to_owned(),
        max_height_px,
        state,
        palette: *p,
    })
    .into_any_element()
}

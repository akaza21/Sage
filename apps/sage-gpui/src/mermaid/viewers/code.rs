//! Read-only syntax-highlighted Code artifact viewer with language pill, line numbers,
//! virtualized scrolling, Copy, and Export.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use gpui::{
    AnyElement, App, Entity, FontWeight, IntoElement, ParentElement as _, RenderOnce, SharedString,
    Styled as _, ViewElement, Window, div, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{ActiveTheme as _, IconName, Sizable as _, h_flex, v_flex};

use super::super::card::copy_toast;
use super::super::export::{export_raw_bytes, sanitize_filename_stem};
use super::super::highlight::{
    HighlightedLine, highlight_code_lines, normalize_code_language, render_highlighted_code_list,
};
use crate::state::WorkbenchState;
use crate::theme::SagePalette;

struct CachedCodeState {
    key: (u64, String, bool),
    lines: Arc<Vec<HighlightedLine>>,
    max_chars: usize,
    truncated: bool,
}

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
        let mut h = DefaultHasher::new();
        self.source.hash(&mut h);
        let cache_key = (h.finish(), lang.to_owned(), p.is_dark);

        let cache = window.use_keyed_state(
            SharedString::from(format!("code-viewer-cache-{id}")),
            cx,
            |_, cx| {
                let (lines, max_chars, truncated) =
                    highlight_code_lines(&self.source, lang, cx.theme().highlight_theme.as_ref());
                CachedCodeState {
                    key: cache_key.clone(),
                    lines: Arc::new(lines),
                    max_chars,
                    truncated,
                }
            },
        );
        let (lines, max_chars, truncated) = {
            let needs_refresh = cache.read(cx).key != cache_key;
            if needs_refresh {
                let (hl_lines, mc, tr) =
                    highlight_code_lines(&self.source, lang, cx.theme().highlight_theme.as_ref());
                let arc = Arc::new(hl_lines);
                cache.update(cx, |s, _| {
                    s.key = cache_key;
                    s.lines = arc.clone();
                    s.max_chars = mc;
                    s.truncated = tr;
                });
                (arc, mc, tr)
            } else {
                let st = cache.read(cx);
                (st.lines.clone(), st.max_chars, st.truncated)
            }
        };

        let line_count = lines.len();
        let line_badge = if truncated {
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
                        div()
                            .px(px(6.0))
                            .py(px(1.0))
                            .rounded(px(4.0))
                            .bg(p.row_selected)
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.accent_text)
                            .child(display_lang),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(p.text_muted)
                            .child(line_badge),
                    ),
            )
            .child(
                h_flex()
                    .gap(px(4.0))
                    .items_center()
                    .flex_shrink_0()
                    .child(
                        Button::new(SharedString::from(format!("{id}-code-copy")))
                            .xsmall()
                            .ghost()
                            .compact()
                            .icon(IconName::Copy)
                            .tooltip("Copy code")
                            .on_click(move |_, _, cx| {
                                copy_toast(copy_src.clone(), "Copied code", copy_wb.clone(), cx);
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

        let list = render_highlighted_code_list(&id, lines, max_chars, self.max_height_px, p);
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

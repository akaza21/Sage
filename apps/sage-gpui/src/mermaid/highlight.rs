//! Shared bounded tree-sitter syntax highlighter and virtualized line renderer
//! used by `DiagramCanvas` (Source mode), `viewers/code.rs`, and `viewers/html.rs`.

use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    AnyElement, HighlightStyle, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, Styled as _, StyledText, div, px, uniform_list,
};
use gpui_component::highlighter::{HighlightTheme, SyntaxHighlighter};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Rope, h_flex};

use crate::theme::{MONO_FONT_FAMILY, SagePalette};

const MAX_HIGHLIGHT_BYTES: usize = 256 * 1024;
const MAX_RENDER_LINES: usize = 20_000;
const PARSE_TIMEOUT: Duration = Duration::from_millis(25);

/// Highlighted code line ready for `StyledText` rendering.
#[derive(Debug, Clone)]
pub struct HighlightedLine {
    pub text: String,
    pub highlights: Vec<(Range<usize>, HighlightStyle)>,
}

/// Normalizes common file extensions / fence aliases into `gpui_component` highlighter names.
pub fn normalize_code_language(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "rs" | "rust" => "rust",
        "ts" | "typescript" => "typescript",
        "tsx" => "tsx",
        "js" | "javascript" | "mjs" | "cjs" => "javascript",
        "jsx" => "jsx",
        "py" | "python" => "python",
        "json" | "jsonc" => "json",
        "html" | "htm" | "svg" | "xml" => "html",
        "css" | "scss" => "css",
        "md" | "markdown" => "markdown",
        "sh" | "bash" | "zsh" | "shell" => "bash",
        "sql" => "sql",
        "toml" => "toml",
        "yaml" | "yml" => "yaml",
        "go" => "go",
        "c" | "h" => "c",
        "cpp" | "cc" | "cxx" | "hpp" => "cpp",
        "java" => "java",
        "diff" | "patch" => "diff",
        "mermaid" | "mmd" => "markdown",
        _ => "text",
    }
}

/// Highlights `source` line-by-line using `gpui_component::highlighter::SyntaxHighlighter`
/// with strict byte/line caps and graceful plain-text fallback.
pub fn highlight_code_lines(
    source: &str,
    language: &str,
    theme: &HighlightTheme,
) -> (Vec<HighlightedLine>, usize, bool) {
    let total_lines = source.lines().count().max(1);
    let truncated = total_lines > MAX_RENDER_LINES;
    let lang = normalize_code_language(language);
    let use_ts = lang != "text" && source.len() <= MAX_HIGHLIGHT_BYTES && !truncated;

    if !use_ts {
        let mut max_chars = 0usize;
        let lines = source
            .lines()
            .take(MAX_RENDER_LINES)
            .map(|line| {
                let s = line.trim_end_matches('\r').to_owned();
                max_chars = max_chars.max(s.chars().count());
                HighlightedLine {
                    text: s,
                    highlights: Vec::new(),
                }
            })
            .collect();
        return (lines, max_chars, truncated);
    }

    let rope = Rope::from(source);
    let mut hl = SyntaxHighlighter::new(lang);
    hl.update(None, &rope, Some(PARSE_TIMEOUT));

    let mut out = Vec::with_capacity(total_lines.min(MAX_RENDER_LINES));
    let mut max_chars = 0usize;
    let mut byte_offset = 0usize;
    for raw_line in source.split_inclusive('\n').take(MAX_RENDER_LINES) {
        let line_len = raw_line.len();
        let trimmed = raw_line.trim_end_matches(['\r', '\n']);
        let trimmed_len = trimmed.len();
        max_chars = max_chars.max(trimmed.chars().count());

        let mut line_styles = Vec::new();
        if trimmed_len > 0 {
            let line_range = byte_offset..(byte_offset + trimmed_len);
            for (r, style) in hl.styles(&line_range, theme) {
                let s = r.start.saturating_sub(byte_offset).min(trimmed_len);
                let e = r.end.saturating_sub(byte_offset).min(trimmed_len);
                if s < e && trimmed.is_char_boundary(s) && trimmed.is_char_boundary(e) {
                    line_styles.push((s..e, style));
                }
            }
        }
        out.push(HighlightedLine {
            text: trimmed.to_owned(),
            highlights: line_styles,
        });
        byte_offset += line_len;
    }
    if out.is_empty() {
        out.push(HighlightedLine {
            text: String::new(),
            highlights: Vec::new(),
        });
    }
    (out, max_chars, truncated)
}

/// Renders virtualized, line-numbered, horizontally-scrollable syntax-highlighted code lines.
pub fn render_highlighted_code_list(
    id: impl Into<String>,
    lines: Arc<Vec<HighlightedLine>>,
    max_chars: usize,
    max_height_px: Option<f32>,
    p: SagePalette,
) -> AnyElement {
    let id_str = id.into();
    let count = lines.len().max(1);
    let gutter_w = if count >= 1000 { 48.0 } else { 38.0 };
    let min_w = (max_chars as f32 * 7.4 + gutter_w + 32.0).max(320.0);
    let lines_for_list = lines.clone();
    let list_id = SharedString::from(format!("{id_str}-lines"));

    let list = uniform_list(list_id, count, move |range, _, _| {
        range
            .map(|idx| {
                let entry = lines_for_list.get(idx);
                let line_text = entry.map(|l| l.text.as_str()).unwrap_or("");
                let styled: AnyElement = if let Some(e) = entry
                    && !e.highlights.is_empty()
                {
                    StyledText::new(e.text.clone())
                        .with_highlights(e.highlights.clone())
                        .into_any_element()
                } else {
                    div().child(line_text.to_owned()).into_any_element()
                };
                h_flex()
                    .w_full()
                    .h(px(20.0))
                    .pr(px(14.0))
                    .font_family(MONO_FONT_FAMILY)
                    .text_size(px(12.0))
                    .line_height(px(20.0))
                    .child(
                        div()
                            .w(px(gutter_w))
                            .pr(px(10.0))
                            .flex_shrink_0()
                            .text_right()
                            .text_color(p.text_dim)
                            .child((idx + 1).to_string()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .whitespace_nowrap()
                            .text_color(p.text_body)
                            .child(styled),
                    )
                    .into_any_element()
            })
            .collect()
    })
    .size_full();

    let natural_h = (count as f32 * 20.0 + 16.0).max(60.0);
    let container = div()
        .id(SharedString::from(format!("{id_str}-hscroll")))
        .w_full()
        .bg(p.card)
        .py(px(6.0))
        .overflow_x_scrollbar();
    let container = if let Some(cap) = max_height_px {
        container.h(px(natural_h.min(cap)))
    } else {
        container.flex_1().min_h_0()
    };
    container
        .child(div().min_w(px(min_w)).w_full().h_full().child(list))
        .into_any_element()
}

/// Renders a cached syntax-highlighted Mermaid/SVG source viewer frame for `DiagramCanvas`.
pub(super) fn render_diagram_source_body(
    id: &str,
    source: &str,
    is_raw_svg: bool,
    max_h: f32,
    cs: &gpui::Entity<super::canvas_header::DiagramCanvasState>,
    p: SagePalette,
    cx: &mut gpui::App,
) -> AnyElement {
    use gpui_component::ActiveTheme as _;
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};

    let mut h = DefaultHasher::new();
    source.hash(&mut h);
    let hash = h.finish();
    let (lines, max_chars) = {
        let existing = cs
            .read(cx)
            .cached_source
            .as_ref()
            .and_then(|(k, d, l, m)| (*k == hash && *d == p.is_dark).then(|| (l.clone(), *m)));
        if let Some(hit) = existing {
            hit
        } else {
            let lang = if is_raw_svg { "xml" } else { "mermaid" };
            let (hl_lines, mc, _) =
                highlight_code_lines(source, lang, cx.theme().highlight_theme.as_ref());
            let arc = Arc::new(hl_lines);
            cs.update(cx, |s, _| {
                s.cached_source = Some((hash, p.is_dark, arc.clone(), mc));
            });
            (arc, mc)
        }
    };
    div()
        .w_full()
        .rounded(px(8.0))
        .bg(p.subcard)
        .border_1()
        .border_color(p.hairline)
        .overflow_hidden()
        .child(render_highlighted_code_list(
            format!("{id}-src"),
            lines,
            max_chars,
            Some(max_h),
            p,
        ))
        .into_any_element()
}

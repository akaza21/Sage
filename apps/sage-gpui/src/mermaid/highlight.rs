//! Shared bounded tree-sitter syntax highlighter and virtualized line renderer
//! used by `DiagramCanvas` (Source mode), `viewers/code.rs`, and `viewers/html.rs`.

use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    AnyElement, App, Axis, HighlightStyle, Hsla, InteractiveElement as _, IntoElement,
    ParentElement as _, RenderOnce, ScrollDelta, ScrollEvent, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, StyledText, ViewElement, Window, div, point,
    prelude::FluentBuilder as _, px, uniform_list,
};
use gpui_component::highlighter::{HighlightTheme, SyntaxHighlighter};
pub use gpui_component::scroll::ScrollbarMode;
use gpui_component::scroll::{ScrollableMask, Scrollbar};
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

/// Vertical sizing mode for [`axis_locked_hscroll_box`].
#[derive(Debug, Clone, Copy)]
pub enum HScrollHeight {
    Auto,
    Fixed(f32),
    Fill,
}

struct AxisLockedHScroll {
    id: SharedString,
    height: HScrollHeight,
    bg: Option<Hsla>,
    py_px: f32,
    scrollbar_mode: Option<ScrollbarMode>,
    fits_content: bool,
    content: AnyElement,
}

impl RenderOnce for AxisLockedHScroll {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let handle =
            window.use_keyed_state(SharedString::from(format!("{}-sh", self.id)), cx, |_, _| {
                ScrollHandle::new()
            });
        let sh = handle.read(cx).clone();
        let sh_shift = sh.clone();
        let mask_id = self.id.clone();
        let fill_inner = !matches!(self.height, HScrollHeight::Auto);
        let always_sel = (self.scrollbar_mode == Some(ScrollbarMode::Always))
            .then(|| format!("{}-always-scrollbar", self.id));
        let mut sb = Scrollbar::horizontal(&sh);
        if let Some(mode) = self.scrollbar_mode {
            sb = sb.mode(mode);
        }
        div()
            .relative()
            .when_some(always_sel, |d, sel| d.debug_selector(move || sel.clone()))
            .w_full()
            .when_some(self.bg, |d, bg| d.bg(bg))
            .when(matches!(self.height, HScrollHeight::Fill), |d| {
                d.flex_1().min_h_0()
            })
            .when_some(
                match self.height {
                    HScrollHeight::Fixed(h) => Some(h),
                    _ => None,
                },
                |d, h| d.h(px(h)),
            )
            .child(
                div()
                    .id(self.id)
                    .w_full()
                    .when(fill_inner, |d| d.h_full())
                    .when(self.py_px > 0.0, |d| d.py(px(self.py_px)))
                    .overflow_x_scroll()
                    .restrict_scroll_to_axis()
                    .track_scroll(&sh)
                    .on_scroll(move |ev: &ScrollEvent, window, cx| {
                        if !ev.modifiers.shift {
                            return;
                        }
                        let dy = match ev.delta {
                            ScrollDelta::Lines(pt) => pt.y * 48.0,
                            ScrollDelta::Pixels(pt) => f32::from(pt.y),
                        };
                        if dy.abs() <= 0.01 {
                            return;
                        }
                        let max_x = f32::from(sh_shift.max_offset().x).abs();
                        if max_x > 0.5 {
                            let cur = sh_shift.offset();
                            let next_x = (f32::from(cur.x) + dy).clamp(-max_x, 0.0);
                            sh_shift.set_offset(point(px(next_x), cur.y));
                            window.refresh();
                            cx.stop_propagation();
                        }
                    })
                    .map(|area| {
                        if self.fits_content {
                            let content = div().flex_shrink_0().min_w_full();
                            area.flex().child(content.child(self.content))
                        } else {
                            area.child(self.content)
                        }
                    }),
            )
            .child(ScrollableMask::new(Axis::Horizontal, &sh).id(mask_id))
            .child(sb)
    }
}

/// Shared horizontally-scrollable container that keeps vertical mouse-wheel scrolling on the
/// enclosing transcript/page and pans sideways only on horizontal trackpad gestures or
/// `Shift + Wheel` (`L2`). Reused across diagrams (`Some(ScrollbarMode::Always)`), code blocks,
/// CSV tables, and diff views (`None` = OS/theme default) (`V6`/`T6`).
pub fn axis_locked_hscroll_box(
    id: impl Into<SharedString>,
    height: HScrollHeight,
    bg: Option<Hsla>,
    py_px: f32,
    scrollbar_mode: Option<ScrollbarMode>,
    content: AnyElement,
) -> AnyElement {
    ViewElement::new(AxisLockedHScroll {
        id: id.into(),
        height,
        bg,
        py_px,
        scrollbar_mode,
        fits_content: false,
        content,
    })
    .into_any_element()
}

/// Sideways scroll area as wide as the unwrapped `lines` need, with a scrollbar that stays visible
/// while they do not fit.
pub fn unwrapped_lines(id: SharedString, lines: AnyElement) -> AnyElement {
    ViewElement::new(AxisLockedHScroll {
        id,
        height: HScrollHeight::Auto,
        bg: None,
        py_px: 0.0,
        scrollbar_mode: Some(ScrollbarMode::Always),
        fits_content: true,
        content: lines,
    })
    .into_any_element()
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
    let height = match max_height_px {
        Some(cap) => HScrollHeight::Fixed(natural_h.min(cap)),
        None => HScrollHeight::Fill,
    };
    axis_locked_hscroll_box(
        format!("{id_str}-hscroll"),
        height,
        Some(p.card),
        6.0,
        None,
        div()
            .min_w(px(min_w))
            .w_full()
            .h_full()
            .child(list)
            .into_any_element(),
    )
}

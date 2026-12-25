use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    AnyElement, App, Axis, HighlightStyle, Hsla, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, RenderOnce, ScrollEvent, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, StyledText, ViewElement, Window, div, point,
    prelude::FluentBuilder as _, px, uniform_list,
};
use gpui_component::highlighter::{HighlightTheme, SyntaxHighlighter};
pub use gpui_component::scroll::ScrollbarMode;
use gpui_component::scroll::{ScrollableMask, Scrollbar};
use gpui_component::{ActiveTheme as _, Rope, h_flex};

use crate::theme::{MONO_FONT_FAMILY, SagePalette};

const MAX_HIGHLIGHT_BYTES: usize = 256 * 1024;
const MAX_RENDER_LINES: usize = 20_000;
const PARSE_TIMEOUT: Duration = Duration::from_millis(25);
const WHEEL_LINE: Pixels = px(48.0);

#[derive(Debug, Clone)]
pub struct HighlightedLine {
    pub text: SharedString,
    pub highlights: Vec<(Range<usize>, HighlightStyle)>,
}

#[derive(Debug, Default)]
pub struct HighlightedCode {
    pub lines: Vec<HighlightedLine>,
    pub max_chars: usize,
    pub truncated: bool,
}

pub(super) fn normalize_code_language(raw: &str) -> &'static str {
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

pub fn highlight_code_lines(
    source: &str,
    language: &str,
    theme: &HighlightTheme,
) -> HighlightedCode {
    let truncated = source.lines().nth(MAX_RENDER_LINES).is_some();
    let language = normalize_code_language(language);
    let has_colors = language != "text" && source.len() <= MAX_HIGHLIGHT_BYTES && !truncated;
    let colors = has_colors.then(|| {
        let mut colors = SyntaxHighlighter::new(language);
        colors.update(None, &Rope::from(source), Some(PARSE_TIMEOUT));
        colors
    });

    let (mut lines, mut max_chars, mut start) = (Vec::new(), 0, 0);
    for raw in source.split_inclusive('\n').take(MAX_RENDER_LINES) {
        let text = raw.trim_end_matches(['\r', '\n']);
        let within = |at: usize| at.saturating_sub(start).min(text.len());
        let styles = colors.as_ref().filter(|_| !text.is_empty());
        let styles = styles.map(|colors| colors.styles(&(start..start + text.len()), theme));
        let highlights = styles
            .into_iter()
            .flatten()
            .map(|(range, style)| (within(range.start)..within(range.end), style))
            .filter(|(range, _)| text.get(range.clone()).is_some_and(|part| !part.is_empty()))
            .collect();
        max_chars = max_chars.max(text.chars().count());
        lines.push(HighlightedLine {
            text: text.to_owned().into(),
            highlights,
        });
        start += raw.len();
    }
    if lines.is_empty() && has_colors {
        lines.push(HighlightedLine {
            text: SharedString::default(),
            highlights: Vec::new(),
        });
    }
    HighlightedCode {
        lines,
        max_chars,
        truncated,
    }
}

pub(super) fn highlighted_code(
    id: &str,
    source: &str,
    language: &str,
    window: &mut Window,
    cx: &mut App,
) -> Arc<HighlightedCode> {
    let mut hasher = DefaultHasher::new();
    (source, normalize_code_language(language)).hash(&mut hasher);
    let key = (hasher.finish(), cx.theme().is_dark());
    let id = SharedString::from(format!("{id}-highlighted"));
    let kept = window.use_keyed_state(id, cx, |_, _| None);
    if let Some((kept_key, code)) = kept.read(cx)
        && *kept_key == key
    {
        return Arc::clone(code);
    }
    let code = highlight_code_lines(source, language, &cx.theme().highlight_theme);
    let code = Arc::new(code);
    kept.update(cx, |kept, _| *kept = Some((key, code.clone())));
    code
}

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
        let id = self.id;
        let handle = window.use_keyed_state(SharedString::from(format!("{id}-sh")), cx, |_, _| {
            ScrollHandle::new()
        });
        let handle = handle.read(cx).clone();
        let mut scrollbar = Scrollbar::horizontal(&handle);
        if let Some(mode) = self.scrollbar_mode {
            scrollbar = scrollbar.mode(mode);
        }
        let outer = div()
            .relative()
            .when(self.scrollbar_mode == Some(ScrollbarMode::Always), |d| {
                d.debug_selector(|| format!("{id}-always-scrollbar"))
            })
            .w_full()
            .when_some(self.bg, |d, bg| d.bg(bg));
        let outer = match self.height {
            HScrollHeight::Auto => outer,
            HScrollHeight::Fixed(height) => outer.h(px(height)),
            HScrollHeight::Fill => outer.flex_1().min_h_0(),
        };
        let shifted = handle.clone();
        let area = div()
            .id(id.clone())
            .w_full()
            .when(!matches!(self.height, HScrollHeight::Auto), |d| d.h_full())
            .py(px(self.py_px))
            .overflow_x_scroll()
            .restrict_scroll_to_axis()
            .track_scroll(&handle)
            .on_scroll(move |event: &ScrollEvent, window, cx| {
                let by = event.delta.pixel_delta(WHEEL_LINE).y;
                let (at, end) = (shifted.offset(), shifted.max_offset().x.abs());
                if event.modifiers.shift && by.abs() > px(0.01) && end > px(0.5) {
                    shifted.set_offset(point((at.x + by).clamp(-end, px(0.0)), at.y));
                    window.refresh();
                    cx.stop_propagation();
                }
            });
        let area = if self.fits_content {
            let content = div().flex_shrink_0().min_w_full();
            area.flex().child(content.child(self.content))
        } else {
            area.child(self.content)
        };
        outer
            .child(area)
            .child(ScrollableMask::new(Axis::Horizontal, &handle).id(id))
            .child(scrollbar)
    }
}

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

pub(super) fn render_highlighted_code_list(
    id: String,
    code: &Arc<HighlightedCode>,
    max_height_px: Option<f32>,
    p: SagePalette,
) -> AnyElement {
    let count = code.lines.len().max(1);
    let gutter_w = if count >= 1000 { 48.0 } else { 38.0 };
    let min_w = (code.max_chars as f32 * 7.4 + gutter_w + 32.0).max(320.0);
    let code = code.clone();
    let list_id = SharedString::from(format!("{id}-lines"));
    let list = uniform_list(list_id, count, move |range, _, _| {
        let number = |index: usize| {
            div()
                .w(px(gutter_w))
                .pr(px(10.0))
                .flex_shrink_0()
                .text_right()
                .text_color(p.text_dim)
                .child((index + 1).to_string())
        };
        range
            .map(|index| {
                let text = code.lines.get(index).map(|line| {
                    StyledText::new(line.text.clone()).with_highlights(line.highlights.clone())
                });
                h_flex()
                    .w_full()
                    .h(px(20.0))
                    .pr(px(14.0))
                    .font_family(MONO_FONT_FAMILY)
                    .text_size(px(12.0))
                    .line_height(px(20.0))
                    .child(number(index))
                    .child(
                        div()
                            .flex_1()
                            .whitespace_nowrap()
                            .text_color(p.text_body)
                            .children(text),
                    )
            })
            .collect()
    })
    .size_full();

    let natural_h = (count as f32 * 20.0 + 16.0).max(60.0);
    let height = max_height_px.map_or(HScrollHeight::Fill, |most| {
        HScrollHeight::Fixed(natural_h.min(most))
    });
    let content = div().min_w(px(min_w)).size_full().child(list);
    axis_locked_hscroll_box(
        format!("{id}-hscroll"),
        height,
        Some(p.card),
        6.0,
        None,
        content.into_any_element(),
    )
}

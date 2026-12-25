//! Shared Markdown `TextViewStyle` (wrapping code blocks, horizontal-scroll tables, compact copy-pill
//! clearance, box-drawing monospace fallbacks), retained `TextViewState` lifecycle with zero
//! per-frame rehashing (`S-74`), and line-accurate `ScrollHandle` reveal helpers for
//! `SelectableMarkdown` (whose `TextView` builder lives in `md_view`).

mod table_footer;

use gpui::{
    AnyElement, App, AppContext as _, Bounds, ClipboardItem, Context, ElementId, Entity,
    FontFallbacks, Hsla, InteractiveElement as _, IntoElement as _, Overflow, ParentElement as _,
    Pixels, ScrollHandle, SharedString, StatefulInteractiveElement as _, StyleRefinement,
    Styled as _, Subscription, Window, div, hsla, prelude::FluentBuilder as _, px,
    transparent_black,
};
use gpui_component::text::{RangeHighlight, RenderedText, TextView, TextViewState, TextViewStyle};
use gpui_component::{ActiveTheme as _, Icon, IconName, Theme, h_flex};

use self::table_footer::render_table_footer;
use super::find_registry::{RenderedFindRegistry, find_case_insensitive_ranges};
use super::md_preprocess::preprocess_chat_markdown;
use super::scroll_owner::{ScrollWriteKind, TranscriptScrollOwner, offset_after};
use super::selection_scope::SelectionScope;

#[cfg(windows)]
pub(super) const CODE_BLOCK_MONO_FONT: &str = "Cascadia Mono";
#[cfg(not(windows))]
pub(super) const CODE_BLOCK_MONO_FONT: &str = "JetBrains Mono";

/// Slim top header clearance inside fenced code blocks (`S-91`): reserves a compact `28px` strip
/// for the language badge + Copy button (`y = 4..24px`) above line 1 without adding dead right
/// padding (`pr = 12px`) or doubling 1-line snippet height.
pub const CODE_BLOCK_HEADER_CLEARANCE_PX: f32 = 28.0;
pub const CODE_BLOCK_BOTTOM_PADDING_PX: f32 = 10.0;
pub const CODE_BLOCK_HORIZONTAL_PADDING_PX: f32 = 12.0;
const TABLE_SCROLLBAR_CLEARANCE_PX: f32 = 8.0;

pub(super) fn code_block_font_fallbacks() -> FontFallbacks {
    #[cfg(windows)]
    let list = vec![
        "Consolas".to_owned(),
        "DejaVu Sans Mono".to_owned(),
        "Courier New".to_owned(),
    ];
    #[cfg(not(windows))]
    let list = vec![
        "DejaVu Sans Mono".to_owned(),
        "Menlo".to_owned(),
        "Courier New".to_owned(),
    ];
    FontFallbacks::from_fonts(list)
}

/// Theme-aware opaque pill palette for the top-right code-block corner (lang + Copy).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CodeBlockCornerColors {
    pub bg: Hsla,
    pub border: Hsla,
    pub hover_bg: Hsla,
    pub fg: Hsla,
    pub fg_hover: Hsla,
}

pub fn code_block_corner_colors(theme: &Theme) -> CodeBlockCornerColors {
    let mut bg = theme.background;
    bg.a = 1.0;
    CodeBlockCornerColors {
        bg,
        border: theme.list_active_border,
        hover_bg: theme.secondary_hover,
        fg: theme.muted_foreground,
        fg_hover: theme.foreground,
    }
}

/// Builds the shared `TextViewStyle` for chat transcripts and Markdown artifacts:
/// - Fenced code blocks wrap and grow downwards, use a slim top header clearance
///   (`CODE_BLOCK_HEADER_CLEARANCE_PX`) with normal symmetric horizontal padding
///   (`CODE_BLOCK_HORIZONTAL_PADDING_PX`) so narrow panes never waste 96 px on the right (`S-91`),
///   and use a consistent non-ligature monospace stack covering box-drawing and math glyphs.
/// - Tables with many columns scroll horizontally (`overflow_x: scroll`) once a column would get too
///   narrow to read. `chat_text_view` fits the others into the box.
pub fn chat_text_view_style() -> TextViewStyle {
    let mut code_block = StyleRefinement::default()
        .pt(px(CODE_BLOCK_HEADER_CLEARANCE_PX))
        .pb(px(CODE_BLOCK_BOTTOM_PADDING_PX))
        .px(px(CODE_BLOCK_HORIZONTAL_PADDING_PX))
        .font_family(CODE_BLOCK_MONO_FONT);
    code_block.text.font_fallbacks = Some(code_block_font_fallbacks());

    let mut table = StyleRefinement::default().pb(px(TABLE_SCROLLBAR_CLEARANCE_PX));
    table.overflow.x = Some(Overflow::Scroll);

    TextViewStyle::default().code_block(code_block).table(table)
}

/// The number of columns of the widest table in `text`.
pub(super) fn table_columns(text: &str) -> usize {
    let dividers = text.lines().filter_map(|line| {
        let divider = line.trim_matches([' ', '>', '|', '\r']);
        (divider.contains("-") && divider.chars().all(|c| matches!(c, '-' | '|' | ':' | ' ')))
            .then(|| divider.split('|').count())
    });
    dividers.max().unwrap_or(0)
}

/// Applies the chat style with the code-block corner and the table scrollbar to `view`. Cells wrap
/// until the table fits its box, unless it has many columns or an equal share of the pane's `width`
/// would split long words.
pub(super) fn chat_text_view(view: TextView, columns: usize, width: Option<Pixels>) -> TextView {
    const MAX_FITTED_COLUMNS: usize = 4;
    const LONG_WORD_COLUMN_PX: f32 = 135.0;
    const PANE_PADDING_PX: f32 = 32.0;
    let room = LONG_WORD_COLUMN_PX * columns as f32 + PANE_PADDING_PX;
    let too_narrow = width.is_some_and(|width| width > px(0.0) && width < px(room));
    let style = chat_text_view_style();
    let scrolls = columns > MAX_FITTED_COLUMNS || too_narrow;
    let style = if scrolls {
        style
    } else {
        style.table(StyleRefinement::default())
    };
    view.style(style)
        .code_block_actions(|block, _, cx| render_code_block_corner(block.lang(), block.code(), cx))
        .table_actions(move |table, window, cx| render_table_footer(table, scrolls, window, cx))
}

/// Shows the one fenced block in `view` with its own line breaks only and without its box, which
/// `render_text_drawing` draws around the scroll area.
pub(super) fn text_drawing_view(view: TextView) -> TextView {
    let mut style = chat_text_view_style();
    style.code_block = style
        .code_block
        .whitespace_nowrap()
        .bg(transparent_black())
        .border_0();
    view.style(style).code_block_actions(|_, _, _| div())
}

/// Renders the slim top-right language label + Copy button strip inside fenced code blocks (`S-91`),
/// tucked cleanly into the `y = 4..24px` header clearance above line 1.
pub(super) fn render_code_block_corner(
    lang: Option<SharedString>,
    code: SharedString,
    cx: &App,
) -> AnyElement {
    let colors = code_block_corner_colors(cx.theme());
    let lang = lang.filter(|l| !l.trim().is_empty());
    let has_lang = lang.is_some();
    h_flex()
        .mt(px(-5.0))
        .h(px(22.0))
        .items_center()
        .gap(px(4.0))
        .pl(if has_lang { px(6.0) } else { px(1.0) })
        .pr(px(1.0))
        .rounded(px(5.0))
        .bg(colors.bg)
        .border_1()
        .border_color(colors.border)
        .when_some(lang, |row, label| {
            row.child(
                div()
                    .max_w(px(64.0))
                    .truncate()
                    .text_size(px(10.0))
                    .text_color(colors.fg)
                    .child(label),
            )
        })
        .child(
            h_flex()
                .id("copy-code-block")
                .size(px(20.0))
                .rounded(px(4.0))
                .items_center()
                .justify_center()
                .cursor_pointer()
                .text_color(colors.fg)
                .hover(move |s| s.bg(colors.hover_bg).text_color(colors.fg_hover))
                .on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(code.to_string()));
                })
                .child(Icon::new(IconName::Copy).size(px(11.0))),
        )
        .into_any_element()
}

pub(super) fn find_background(is_active: bool, is_dark: bool) -> Hsla {
    let (hue, saturation, lightness, alpha) = match (is_active, is_dark) {
        (false, true) => (42.0, 0.85, 0.55, 0.28),
        (false, false) => (45.0, 0.95, 0.55, 0.36),
        (true, true) => (32.0, 0.95, 0.55, 0.62),
        (true, false) => (32.0, 0.95, 0.52, 0.58),
    };
    hsla(hue / 360.0, saturation, lightness, alpha)
}

#[derive(Clone, PartialEq)]
pub(super) struct ShownFind {
    pub query: SharedString,
    pub occurrence: Option<usize>,
    pub jump_nonce: u64,
}

impl ShownFind {
    fn paint(&self, view: &Entity<TextViewState>, reveals: bool, cx: &mut App) {
        let shown = view.read(cx).rendered_text();
        let ranges = find_case_insensitive_ranges(shown.as_str(), &self.query);
        let is_dark = cx.theme().is_dark();
        let current = self.occurrence.and_then(|ix| ranges.get(ix).cloned());
        let highlights: Vec<_> = (ranges.into_iter().enumerate())
            .map(|(ix, range)| {
                let is_active = self.occurrence == Some(ix);
                RangeHighlight::new(range, find_background(is_active, is_dark))
            })
            .collect();
        view.update(cx, |view, cx| {
            if highlights.is_empty() {
                return view.clear_range_highlights(cx);
            }
            let _ = view.set_range_highlights(highlights, cx);
            if let Some(range) = current.filter(|_| reveals) {
                let _ = view.reveal_range(range, cx);
            }
        });
    }
}

/// Scrolls an enclosing `overflow_y_scroll` container so `line_bounds` (in window coordinates)
/// lands comfortably in the upper third of the viewport.
pub(super) fn scroll_handle_reveal_bounds(
    scope: SelectionScope,
    handle: &ScrollHandle,
    line_bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    let view = handle.bounds();
    let height = view.size.height;
    if height <= px(1.0) {
        return;
    }
    let margin = px(16.0).min(height * 0.2);
    if line_bounds.top() >= view.top() + margin && line_bounds.bottom() <= view.bottom() - margin {
        return TranscriptScrollOwner::disarm_find_reveal(scope, cx);
    }
    let next_y = offset_after(handle, line_bounds.top() - (view.top() + height * 0.30));
    let kind = ScrollWriteKind::FindReveal;
    if TranscriptScrollOwner::apply_offset(scope, handle, kind, next_y, cx) {
        window.refresh();
    }
}

struct RetainedMarkdown {
    raw_text: SharedString,
    table_columns: usize,
    preserve_soft_breaks: bool,
    find: Option<ShownFind>,
    revealed_nonce: u64,
    rendered: Option<RenderedText>,
    state: Entity<TextViewState>,
    _parse_sub: Subscription,
}

impl RetainedMarkdown {
    fn awaits_reveal(&self) -> bool {
        (self.find.as_ref()).is_some_and(|find| {
            find.occurrence.is_some()
                && !matches!(find.jump_nonce, 0)
                && find.jump_nonce != self.revealed_nonce
        })
    }

    fn on_parsed(&mut self, scope: SelectionScope, cx: &mut Context<Self>) {
        let rendered = self.state.read(cx).rendered_text();
        if self.rendered.as_ref() == Some(&rendered) {
            return;
        }
        let reveals = self.awaits_reveal();
        if let Some(find) = &self.find {
            if reveals && !rendered.is_empty() {
                self.revealed_nonce = find.jump_nonce;
                TranscriptScrollOwner::drop_intercept(scope, cx);
            }
            find.paint(&self.state, reveals, cx);
        }
        self.rendered = Some(rendered);
        RenderedFindRegistry::notify_scope_dirty(scope, cx);
    }

    fn show_find(
        &mut self,
        find: Option<ShownFind>,
        scope: SelectionScope,
        has_new_text: bool,
        cx: &mut App,
    ) {
        let Some(find) = find else {
            if self.find.take().is_some() {
                (self.revealed_nonce, self.rendered) = (0, None);
                (self.state).update(cx, |view, cx| view.clear_range_highlights(cx));
            }
            return;
        };
        let rendered = self.state.read(cx).rendered_text();
        let was_parsed = self.rendered.as_ref() != Some(&rendered);
        let last_nonce = self.find.as_ref().map_or(0, |last| last.jump_nonce);
        if !has_new_text && !was_parsed && self.find.as_ref() == Some(&find) {
            return;
        }
        let is_new_jump = find.jump_nonce != last_nonce;
        let find = self.find.insert(find).clone();
        let reveals = find.occurrence.is_some()
            && find.jump_nonce != 0
            && (is_new_jump || was_parsed && find.jump_nonce != self.revealed_nonce);
        if reveals && !rendered.is_empty() {
            self.revealed_nonce = find.jump_nonce;
            TranscriptScrollOwner::drop_intercept(scope, cx);
            TranscriptScrollOwner::arm_find_reveal(scope, cx);
        }
        self.rendered = Some(rendered);
        find.paint(&self.state, reveals, cx);
    }
}

fn prepare_markdown_source(raw: &str, preserve_soft_breaks: bool) -> String {
    if preserve_soft_breaks {
        preprocess_chat_markdown(raw)
    } else if raw.contains('\r') {
        raw.replace("\r\n", "\n")
    } else {
        raw.to_owned()
    }
}

/// The kept view of a text, up to date with its words and with Find, and the columns of its
/// widest table.
pub(super) fn sync_retained_markdown(
    id: &ElementId,
    text: SharedString,
    scope: SelectionScope,
    preserve_soft_breaks: bool,
    (find, known_view): (Option<ShownFind>, Option<Entity<TextViewState>>),
    window: &mut Window,
    cx: &mut App,
) -> (Entity<TextViewState>, usize) {
    let state_key = SharedString::from(format!("smd-state/{id}"));
    let raw_text = text.clone();
    let retained = window.use_keyed_state(state_key, cx, move |_, cx| {
        let source = prepare_markdown_source(&raw_text, preserve_soft_breaks);
        let state = known_view.unwrap_or_else(|| cx.new(|cx| TextViewState::markdown(&source, cx)));
        state.update(cx, |state, cx| {
            state.clear_range_highlights(cx);
            state.set_text(&source, cx);
        });
        RetainedMarkdown {
            table_columns: table_columns(&raw_text),
            raw_text,
            preserve_soft_breaks,
            find: None,
            revealed_nonce: 0,
            rendered: Some(state.read(cx).rendered_text()),
            _parse_sub: cx.observe(&state, move |retained: &mut RetainedMarkdown, _, cx| {
                retained.on_parsed(scope, cx);
            }),
            state,
        }
    });
    let last = retained.read(cx);
    let has_new_text = last.raw_text != text || last.preserve_soft_breaks != preserve_soft_breaks;
    if !has_new_text && find.is_none() && last.find.is_none() {
        return (last.state.clone(), last.table_columns);
    }
    retained.update(cx, |retained, cx| {
        if has_new_text {
            let source = prepare_markdown_source(&text, preserve_soft_breaks);
            retained.table_columns = table_columns(&text);
            retained.raw_text = text;
            retained.preserve_soft_breaks = preserve_soft_breaks;
            (retained.state).update(cx, |state, cx| state.set_text(&source, cx));
        }
        retained.show_find(find, scope, has_new_text, cx);
        if has_new_text && retained.find.is_none() {
            retained.rendered = None;
        }
        (retained.state.clone(), retained.table_columns)
    })
}

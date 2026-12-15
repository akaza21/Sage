//! Shared Markdown `TextViewStyle` (horizontal-scroll code blocks & tables, compact copy-pill
//! clearance, box-drawing monospace fallbacks), retained `TextViewState` lifecycle with zero
//! per-frame rehashing (`S-74`), and line-accurate `ScrollHandle` reveal for `SelectableMarkdown`.

use gpui::{
    AnyElement, App, AppContext as _, Bounds, ClipboardItem, ElementId, Entity, FontFallbacks,
    Hsla, InteractiveElement as _, IntoElement as _, Overflow, ParentElement as _, Pixels,
    ScrollHandle, SharedString, StatefulInteractiveElement as _, StyleRefinement, Styled as _,
    Subscription, Window, div, hsla, prelude::FluentBuilder as _, px,
};
use gpui_component::text::{RangeHighlight, RenderedText, TextView, TextViewState, TextViewStyle};
use gpui_component::{ActiveTheme as _, Icon, IconName, Theme, h_flex};

use super::find_registry::{RenderedFindRegistry, find_case_insensitive_ranges};
use super::md_links::{
    MarkdownLinkTarget, handle_markdown_link_click, render_table_scroll_footer, resolve_cached_link,
};
use super::md_preprocess::preprocess_chat_markdown;
use super::selection_scope::SelectionScope;
use crate::state::WorkbenchState;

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
        border: theme.ring,
        hover_bg: theme.secondary_hover,
        fg: theme.muted_foreground,
        fg_hover: theme.foreground,
    }
}

/// Builds the shared `TextViewStyle` for chat transcripts and Markdown artifacts:
/// - Fenced code blocks never wrap (`whitespace_nowrap` + `overflow_x: scroll`), use a slim top
///   header clearance (`CODE_BLOCK_HEADER_CLEARANCE_PX`) with normal symmetric horizontal padding
///   (`CODE_BLOCK_HORIZONTAL_PADDING_PX`) so narrow panes never waste 96 px on the right (`S-91`),
///   and use a consistent non-ligature monospace stack covering box-drawing and math glyphs.
/// - Tables scroll horizontally (`overflow_x: scroll`) with a cell floor so inline code tokens
///   like `--permission-prompt-tool stdio` never crush mid-token.
pub fn chat_text_view_style() -> TextViewStyle {
    let mut code_block = StyleRefinement::default()
        .pt(px(CODE_BLOCK_HEADER_CLEARANCE_PX))
        .pb(px(CODE_BLOCK_BOTTOM_PADDING_PX))
        .px(px(CODE_BLOCK_HORIZONTAL_PADDING_PX))
        .font_family(CODE_BLOCK_MONO_FONT)
        .whitespace_nowrap();
    code_block.text.font_fallbacks = Some(code_block_font_fallbacks());
    code_block.overflow.x = Some(Overflow::Scroll);
    code_block.restrict_scroll_to_axis = Some(true);

    let mut table = StyleRefinement::default();
    table.overflow.x = Some(Overflow::Scroll);

    let table_cell = StyleRefinement::default().min_w(px(140.0));

    TextViewStyle::default()
        .code_block(code_block)
        .table(table)
        .table_cell(table_cell)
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

/// Applies inline Find-in-chat `RangeHighlight` spans to `tv_state` and optionally reveals the
/// active match line inside its enclosing scroll container.
pub(super) fn sync_markdown_find_highlights(
    tv_state: &Entity<TextViewState>,
    query_lower: Option<&str>,
    active_occurrence: Option<usize>,
    should_reveal: bool,
    cx: &mut App,
) {
    let Some(needle) = query_lower.filter(|q| !q.is_empty()) else {
        tv_state.update(cx, |s, cx| s.clear_range_highlights(cx));
        return;
    };
    let rendered = tv_state.read(cx).rendered_text();
    let ranges = find_case_insensitive_ranges(rendered.as_str(), needle);
    if ranges.is_empty() {
        tv_state.update(cx, |s, cx| s.clear_range_highlights(cx));
        return;
    }
    let is_dark = cx.theme().is_dark();
    let inactive_bg = if is_dark {
        hsla(42.0 / 360.0, 0.85, 0.55, 0.28)
    } else {
        hsla(45.0 / 360.0, 0.95, 0.55, 0.36)
    };
    let active_bg = if is_dark {
        hsla(32.0 / 360.0, 0.95, 0.55, 0.62)
    } else {
        hsla(32.0 / 360.0, 0.95, 0.52, 0.58)
    };
    let active_range = active_occurrence.and_then(|idx| ranges.get(idx).cloned());
    let highlights: Vec<RangeHighlight> = ranges
        .into_iter()
        .enumerate()
        .map(|(idx, range)| {
            let bg = if active_occurrence == Some(idx) {
                active_bg
            } else {
                inactive_bg
            };
            RangeHighlight::new(range, bg)
        })
        .collect();
    tv_state.update(cx, |s, cx| {
        let _ = s.set_range_highlights(highlights, cx);
        if should_reveal && let Some(range) = active_range {
            let _ = s.reveal_range(range, cx);
        }
    });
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
    let viewport = handle.bounds();
    let vh = f32::from(viewport.size.height);
    if vh <= 1.0 {
        return;
    }
    let margin = 16.0_f32.min(vh * 0.2);
    let line_top = f32::from(line_bounds.top());
    let line_bottom = f32::from(line_bounds.bottom());
    let vp_top = f32::from(viewport.top());
    let vp_bottom = f32::from(viewport.bottom());
    if line_top >= vp_top + margin && line_bottom <= vp_bottom - margin {
        super::scroll_owner::TranscriptScrollOwner::disarm_find_reveal(scope, cx);
        return;
    }
    let target_top = vp_top + vh * 0.30;
    let delta_y = line_top - target_top;
    let cur = handle.offset();
    let max_y = f32::from(handle.max_offset().y).abs();
    let next_y = (f32::from(cur.y) - delta_y).clamp(-max_y, 0.0);
    if super::scroll_owner::TranscriptScrollOwner::apply_offset(
        scope,
        handle,
        super::scroll_owner::ScrollWriteKind::FindReveal,
        next_y,
        cx,
    ) {
        window.refresh();
    }
}

pub(super) struct FindSyncSpec {
    pub query: Option<SharedString>,
    pub active_occurrence: Option<usize>,
    pub jump_nonce: u64,
}

struct RetainedMarkdown {
    raw_text: SharedString,
    preserve_soft_breaks: bool,
    last_find_query: Option<SharedString>,
    last_find_occurrence: Option<usize>,
    last_find_jump_nonce: u64,
    last_revealed_nonce: u64,
    last_find_rendered: Option<RenderedText>,
    state: Entity<TextViewState>,
    _parse_sub: Subscription,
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

/// Synchronizes a keyed retained `TextViewState`, doing zero `rendered_text()` hashing when
/// Find is inactive (`S-74`) and using `gpui-base`'s O(1) `RenderedText` revision equality to
/// refresh Find counts and highlights whenever an async >4 KiB Markdown parse finishes (`S-62`).
pub(super) fn sync_retained_markdown(
    id: &ElementId,
    text: SharedString,
    scope: SelectionScope,
    preserve_soft_breaks: bool,
    find: FindSyncSpec,
    window: &mut Window,
    cx: &mut App,
) -> Entity<TextViewState> {
    let state_key = SharedString::from(format!("smd-state/{id}"));
    let initial_raw = text.clone();
    let retained = window.use_keyed_state(state_key, cx, move |_, cx| {
        let processed = prepare_markdown_source(initial_raw.as_str(), preserve_soft_breaks);
        let state = cx.new(|cx| TextViewState::markdown(processed.as_str(), cx));
        let initial_rendered = state.read(cx).rendered_text();
        let parse_sub = cx.observe(
            &state,
            move |retained: &mut RetainedMarkdown, tv_state, cx| {
                let cur_rendered = tv_state.read(cx).rendered_text();
                if retained.last_find_rendered.as_ref() == Some(&cur_rendered) {
                    return;
                }
                retained.last_find_rendered = Some(cur_rendered);
                if let Some(query) = retained.last_find_query.clone().filter(|q| !q.is_empty()) {
                    let reveal = retained.last_find_jump_nonce != 0
                        && retained.last_find_jump_nonce != retained.last_revealed_nonce
                        && retained.last_find_occurrence.is_some();
                    if reveal && !tv_state.read(cx).rendered_text().is_empty() {
                        retained.last_revealed_nonce = retained.last_find_jump_nonce;
                        super::resize_anchor::clear_reveal_intercept(scope, cx);
                    }
                    sync_markdown_find_highlights(
                        &tv_state,
                        Some(query.as_str()),
                        retained.last_find_occurrence,
                        reveal,
                        cx,
                    );
                }
                RenderedFindRegistry::notify_scope_dirty(scope, cx);
            },
        );
        RetainedMarkdown {
            raw_text: initial_raw,
            preserve_soft_breaks,
            last_find_query: None,
            last_find_occurrence: None,
            last_find_jump_nonce: 0,
            last_revealed_nonce: 0,
            last_find_rendered: Some(initial_rendered),
            state,
            _parse_sub: parse_sub,
        }
    });

    let (tv_state, text_changed, find_changed, jump_changed, had_find_query, prev_rendered) = {
        let cur = retained.read(cx);
        let text_changed = cur.raw_text != text || cur.preserve_soft_breaks != preserve_soft_breaks;
        let jump_changed = cur.last_find_jump_nonce != find.jump_nonce;
        let find_changed = cur.last_find_query != find.query
            || cur.last_find_occurrence != find.active_occurrence
            || jump_changed;
        (
            cur.state.clone(),
            text_changed,
            find_changed,
            jump_changed,
            cur.last_find_query.is_some(),
            cur.last_find_rendered.clone(),
        )
    };
    if text_changed {
        let next_raw = text.clone();
        let processed = prepare_markdown_source(next_raw.as_str(), preserve_soft_breaks);
        retained.update(cx, |r, _| {
            r.raw_text = next_raw;
            r.preserve_soft_breaks = preserve_soft_breaks;
            r.last_find_rendered = None;
        });
        tv_state.update(cx, |state, cx| state.set_text(processed.as_str(), cx));
    }
    if find.query.is_none() {
        if had_find_query {
            retained.update(cx, |r, _| {
                r.last_find_query = None;
                r.last_find_occurrence = None;
                r.last_find_jump_nonce = 0;
                r.last_revealed_nonce = 0;
                r.last_find_rendered = None;
            });
            sync_markdown_find_highlights(&tv_state, None, None, false, cx);
        }
        return tv_state;
    }
    let cur_rendered = tv_state.read(cx).rendered_text();
    let parsed_changed = prev_rendered.as_ref() != Some(&cur_rendered);
    if text_changed || find_changed || parsed_changed {
        let q = find.query.clone();
        let occ = find.active_occurrence;
        let nonce = find.jump_nonce;
        let should_reveal = nonce != 0
            && occ.is_some()
            && (jump_changed || (parsed_changed && nonce != retained.read(cx).last_revealed_nonce));
        let revealed_now = should_reveal && !cur_rendered.is_empty();
        if revealed_now {
            super::resize_anchor::clear_reveal_intercept(scope, cx);
            super::scroll_owner::TranscriptScrollOwner::arm_find_reveal(scope, cx);
        }
        retained.update(cx, |r, _| {
            r.last_find_query = q.clone();
            r.last_find_occurrence = occ;
            r.last_find_jump_nonce = nonce;
            if revealed_now {
                r.last_revealed_nonce = nonce;
            }
            r.last_find_rendered = Some(cur_rendered);
        });
        sync_markdown_find_highlights(&tv_state, q.as_deref(), occ, should_reveal, cx);
    }
    tv_state
}

/// Builds a configured `TextView` element with Sage's shared code-block/table styling,
/// safe link resolution/routing (`S-117`), horizontal-scroll table cue (`S-123`), and
/// optional line-accurate reveal scrolling into an enclosing `ScrollHandle`.
pub(super) fn build_markdown_text_view(
    tv_state: &Entity<TextViewState>,
    scope: SelectionScope,
    selectable: bool,
    reveal_scroll: Option<ScrollHandle>,
    state: Option<Entity<WorkbenchState>>,
) -> AnyElement {
    let link_state = state.clone();
    let click_state = state;
    TextView::new(tv_state)
        .selectable(selectable)
        .style(chat_text_view_style())
        .code_block_actions(|block, _, cx| render_code_block_corner(block.lang(), block.code(), cx))
        .table_actions(|table, _, cx| render_table_scroll_footer(table, cx))
        .when_some(link_state, |tv, st| {
            tv.link(move |link, cx| {
                if resolve_cached_link(link.url.as_str(), &st, cx) == MarkdownLinkTarget::Dead {
                    None
                } else {
                    Some(link.clone())
                }
            })
        })
        .when_some(click_state, |tv, st| {
            tv.on_link_click(move |url, _, _, cx| {
                handle_markdown_link_click(url.as_str(), &st, cx);
            })
        })
        .when_some(reveal_scroll, |tv, handle| {
            tv.on_reveal(move |line_bounds, window, cx| {
                if !super::resize_anchor::handle_markdown_reveal(
                    scope,
                    &handle,
                    line_bounds,
                    window,
                    cx,
                ) {
                    scroll_handle_reveal_bounds(scope, &handle, line_bounds, window, cx);
                }
            })
        })
        .into_any_element()
}

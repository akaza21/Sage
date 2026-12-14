//! Shared Markdown `TextViewStyle` (horizontal-scroll code blocks & tables, box-drawing monospace
//! fallbacks), retained `TextViewState` lifecycle with async >4 KiB Find highlight refresh,
//! and line-accurate `ScrollHandle` reveal for `SelectableMarkdown`.

use gpui::{
    AnyElement, App, AppContext as _, Bounds, ClipboardItem, ElementId, Entity, FontFallbacks,
    Hsla, InteractiveElement as _, IntoElement as _, Overflow, ParentElement as _, Pixels,
    ScrollHandle, SharedString, StatefulInteractiveElement as _, StyleRefinement, Styled as _,
    Subscription, Window, div, hsla, point, prelude::FluentBuilder as _, px,
};
use gpui_component::text::{RangeHighlight, RenderedText, TextView, TextViewState, TextViewStyle};
use gpui_component::{ActiveTheme as _, Icon, IconName, Theme, h_flex};

use super::md_plain::find_case_insensitive_ranges;
use super::md_preprocess::preprocess_chat_markdown;

#[cfg(windows)]
pub(super) const CODE_BLOCK_MONO_FONT: &str = "Cascadia Mono";
#[cfg(not(windows))]
pub(super) const CODE_BLOCK_MONO_FONT: &str = "JetBrains Mono";

/// Top padding reserved inside fenced code blocks so the top-right language/Copy pill
/// (`top: 8px`, height `~28px`) never collides with or covers line 1 of code.
pub const CODE_BLOCK_TOP_CLEARANCE_PX: f32 = 42.0;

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
/// - Fenced code blocks never wrap (`whitespace_nowrap` + `overflow_x: scroll`), reserve top
///   clearance for the top-right Copy pill (`CODE_BLOCK_TOP_CLEARANCE_PX`), and use a consistent
///   non-ligature monospace stack covering box-drawing and math glyphs (`≤`, `─`, `│`).
/// - Tables scroll horizontally (`overflow_x: scroll`) with a cell floor so inline code tokens
///   like `--permission-prompt-tool stdio` never crush mid-token.
pub fn chat_text_view_style() -> TextViewStyle {
    let mut code_block = StyleRefinement::default()
        .pt(px(CODE_BLOCK_TOP_CLEARANCE_PX))
        .font_family(CODE_BLOCK_MONO_FONT)
        .whitespace_nowrap();
    code_block.text.font_fallbacks = Some(code_block_font_fallbacks());
    code_block.overflow.x = Some(Overflow::Scroll);

    let mut table = StyleRefinement::default();
    table.overflow.x = Some(Overflow::Scroll);

    let table_cell = StyleRefinement::default().min_w(px(140.0));

    TextViewStyle::default()
        .code_block(code_block)
        .table(table)
        .table_cell(table_cell)
}

/// Renders the quiet top-right language label + Copy button on fenced code blocks inside an
/// opaque surface pill so long or scrolled code lines never bleed behind the controls.
/// Supplying `code_block_actions` also gives `gpui-base`'s `CodeBlock` a stateful `ElementId`,
/// enabling native horizontal scrolling for wide lines and ASCII diagrams.
pub(super) fn render_code_block_corner(
    lang: Option<SharedString>,
    code: SharedString,
    cx: &App,
) -> AnyElement {
    let colors = code_block_corner_colors(cx.theme());
    let lang = lang.filter(|l| !l.trim().is_empty());
    let has_lang = lang.is_some();
    h_flex()
        .items_center()
        .gap(px(4.0))
        .pl(if has_lang { px(8.0) } else { px(2.0) })
        .pr(px(2.0))
        .py(px(2.0))
        .rounded(px(6.0))
        .bg(colors.bg)
        .border_1()
        .border_color(colors.border)
        .when_some(lang, |row, label| {
            row.child(div().text_size(px(11.0)).text_color(colors.fg).child(label))
        })
        .child(
            h_flex()
                .id("copy-code-block")
                .size(px(22.0))
                .rounded(px(4.5))
                .items_center()
                .justify_center()
                .cursor_pointer()
                .text_color(colors.fg)
                .hover(move |s| s.bg(colors.hover_bg).text_color(colors.fg_hover))
                .on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(code.to_string()));
                })
                .child(Icon::new(IconName::Copy).size(px(11.5))),
        )
        .into_any_element()
}

fn rendered_text_signature(rendered: &RenderedText) -> (usize, u64) {
    let s = rendered.as_str();
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in s.as_bytes() {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    (s.len(), hash)
}

/// Applies inline Find-in-chat `RangeHighlight` spans to `tv_state` and reveals the active match.
pub(super) fn sync_markdown_find_highlights(
    tv_state: &Entity<TextViewState>,
    query_lower: Option<&str>,
    active_occurrence: Option<usize>,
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
        if let Some(range) = active_range {
            let _ = s.reveal_range(range, cx);
        }
    });
}

/// Scrolls an enclosing `overflow_y_scroll` container so `line_bounds` (in window coordinates)
/// lands comfortably in the upper third of the viewport.
pub(super) fn scroll_handle_reveal_bounds(handle: &ScrollHandle, line_bounds: Bounds<Pixels>) {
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
        return;
    }
    let target_top = vp_top + vh * 0.30;
    let delta_y = line_top - target_top;
    let cur = handle.offset();
    let max_y = f32::from(handle.max_offset().y).abs();
    let next_y = (f32::from(cur.y) - delta_y).clamp(-max_y, 0.0);
    handle.set_offset(point(cur.x, px(next_y)));
}

struct RetainedMarkdown {
    raw_text: SharedString,
    last_find_query: Option<SharedString>,
    last_find_occurrence: Option<usize>,
    last_rendered_len: usize,
    last_rendered_hash: u64,
    state: Entity<TextViewState>,
    _parse_sub: Subscription,
}

/// Synchronizes a keyed retained `TextViewState`, automatically re-applying Find highlights
/// whenever an async >4 KiB Markdown parse finishes.
pub(super) fn sync_retained_markdown(
    id: &ElementId,
    text: SharedString,
    find_query: Option<SharedString>,
    active_find_occurrence: Option<usize>,
    window: &mut Window,
    cx: &mut App,
) -> Entity<TextViewState> {
    let state_key = SharedString::from(format!("smd-state/{id}"));
    let initial_raw = text.clone();
    let retained = window.use_keyed_state(state_key, cx, move |_, cx| {
        let processed = preprocess_chat_markdown(initial_raw.as_str());
        let state = cx.new(|cx| TextViewState::markdown(processed.as_str(), cx));
        let (init_len, init_hash) = rendered_text_signature(&state.read(cx).rendered_text());
        let parse_sub = cx.observe(&state, |retained: &mut RetainedMarkdown, tv_state, cx| {
            let Some(query) = retained.last_find_query.clone().filter(|q| !q.is_empty()) else {
                return;
            };
            let sig = rendered_text_signature(&tv_state.read(cx).rendered_text());
            if sig == (retained.last_rendered_len, retained.last_rendered_hash) {
                return;
            }
            retained.last_rendered_len = sig.0;
            retained.last_rendered_hash = sig.1;
            sync_markdown_find_highlights(
                &tv_state,
                Some(query.as_str()),
                retained.last_find_occurrence,
                cx,
            );
        });
        RetainedMarkdown {
            raw_text: initial_raw,
            last_find_query: None,
            last_find_occurrence: None,
            last_rendered_len: init_len,
            last_rendered_hash: init_hash,
            state,
            _parse_sub: parse_sub,
        }
    });

    let (tv_state, text_changed, find_changed, prev_sig) = {
        let cur = retained.read(cx);
        let text_changed = cur.raw_text != text;
        let find_changed =
            cur.last_find_query != find_query || cur.last_find_occurrence != active_find_occurrence;
        (
            cur.state.clone(),
            text_changed,
            find_changed,
            (cur.last_rendered_len, cur.last_rendered_hash),
        )
    };
    if text_changed {
        let next_raw = text.clone();
        let processed = preprocess_chat_markdown(next_raw.as_str());
        retained.update(cx, |r, _| r.raw_text = next_raw);
        tv_state.update(cx, |state, cx| state.set_text(processed.as_str(), cx));
    }
    let cur_sig = rendered_text_signature(&tv_state.read(cx).rendered_text());
    let parsed_changed = cur_sig != prev_sig;
    if text_changed || find_changed || (find_query.is_some() && parsed_changed) {
        let q = find_query.clone();
        let occ = active_find_occurrence;
        retained.update(cx, |r, _| {
            r.last_find_query = q.clone();
            r.last_find_occurrence = occ;
            r.last_rendered_len = cur_sig.0;
            r.last_rendered_hash = cur_sig.1;
        });
        sync_markdown_find_highlights(&tv_state, q.as_deref(), occ, cx);
    }
    tv_state
}

/// Builds a configured `TextView` element with Sage's shared code-block/table styling and
/// optional line-accurate reveal scrolling into an enclosing `ScrollHandle`.
pub(super) fn build_markdown_text_view(
    tv_state: &Entity<TextViewState>,
    selectable: bool,
    reveal_scroll: Option<ScrollHandle>,
) -> AnyElement {
    TextView::new(tv_state)
        .selectable(selectable)
        .style(chat_text_view_style())
        .code_block_actions(|block, _, cx| render_code_block_corner(block.lang(), block.code(), cx))
        .when_some(reveal_scroll, |tv, handle| {
            tv.on_reveal(move |line_bounds, _, _| {
                scroll_handle_reveal_bounds(&handle, line_bounds);
            })
        })
        .into_any_element()
}

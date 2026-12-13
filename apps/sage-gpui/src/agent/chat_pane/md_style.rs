//! Shared Markdown `TextViewStyle` (horizontal-scroll code blocks & tables, box-drawing monospace
//! fallbacks), semantic Plan checklist rendering, and UTF-8 safe inline Find highlighting.

use std::ops::Range;

use gpui::{
    AnyElement, App, AppContext as _, ClipboardItem, ElementId, Entity, FontFallbacks, FontWeight,
    InteractiveElement as _, IntoElement as _, Overflow, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, StyleRefinement, Styled as _, Window, div, hsla,
    prelude::FluentBuilder as _, px,
};
use gpui_component::text::{RangeHighlight, TextView, TextViewState, TextViewStyle};
use gpui_component::{ActiveTheme as _, Icon, IconName, h_flex, v_flex};

use super::md_preprocess::{
    ParsedPlanChecklist, PlanStepKind, parse_plan_checklist_markdown, preprocess_chat_markdown,
};
use super::selectable_md::{
    ActiveSelectionScope, SelectionCaptureCallback, SelectionScope, scope_container,
};

#[cfg(windows)]
const CODE_BLOCK_MONO_FONT: &str = "Cascadia Mono";
#[cfg(not(windows))]
const CODE_BLOCK_MONO_FONT: &str = "JetBrains Mono";

fn code_block_font_fallbacks() -> FontFallbacks {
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

/// Builds the shared `TextViewStyle` for chat transcripts and Markdown artifacts:
/// - Fenced code blocks never wrap (`whitespace_nowrap` + `overflow_x: scroll`) and use a
///   consistent non-ligature monospace stack covering box-drawing and math glyphs (`≤`, `─`, `│`).
/// - Tables scroll horizontally (`overflow_x: scroll`) with a cell floor so inline code tokens
///   like `--permission-prompt-tool stdio` never crush mid-token.
pub(super) fn chat_text_view_style() -> TextViewStyle {
    let mut code_block = StyleRefinement::default()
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

/// Renders the quiet top-right language label + Copy button on fenced code blocks.
/// Supplying `code_block_actions` also gives `gpui-base`'s `CodeBlock` a stateful `ElementId`,
/// enabling native horizontal scrolling for wide lines and ASCII diagrams.
pub(super) fn render_code_block_corner(
    lang: Option<SharedString>,
    code: SharedString,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let muted = theme.muted_foreground;
    let hover_bg = theme.secondary;
    h_flex()
        .items_center()
        .gap(px(6.0))
        .px(px(6.0))
        .py(px(2.0))
        .when_some(lang.filter(|l| !l.trim().is_empty()), |row, label| {
            row.child(div().text_size(px(11.0)).text_color(muted).child(label))
        })
        .child(
            h_flex()
                .id("copy-code-block")
                .size(px(22.0))
                .rounded(px(5.0))
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(move |s| s.bg(hover_bg))
                .on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(code.to_string()));
                })
                .child(Icon::new(IconName::Copy).size(px(11.5)).text_color(muted)),
        )
        .into_any_element()
}

/// Renders a structured Plan checklist artifact with semantic icons (in-progress dot/ring instead
/// of literal `"[-]"`).
pub(super) fn render_plan_checklist(plan: &ParsedPlanChecklist, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let is_dark = theme.is_dark();
    let accent = theme.primary;
    let success = if is_dark {
        hsla(133.0 / 360.0, 0.36, 0.57, 1.0)
    } else {
        hsla(134.0 / 360.0, 0.49, 0.28, 1.0)
    };
    let danger = hsla(0.0, 0.68, 0.62, 0.80);
    let fg = theme.foreground;
    let muted = theme.muted_foreground;
    let border = theme.border;

    let mut list = v_flex().w_full().gap(px(8.0)).child(
        div()
            .text_size(px(15.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(fg)
            .child(plan.heading.clone()),
    );
    for (kind, label) in &plan.steps {
        let icon: AnyElement = match kind {
            PlanStepKind::Completed => div()
                .size(px(14.0))
                .rounded(px(4.0))
                .bg(success.opacity(0.18))
                .border_1()
                .border_color(success.opacity(0.65))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    Icon::new(IconName::Check)
                        .size(px(10.0))
                        .text_color(success),
                )
                .into_any_element(),
            PlanStepKind::InProgress => div()
                .size(px(14.0))
                .rounded_full()
                .bg(accent.opacity(0.16))
                .border_1()
                .border_color(accent)
                .flex()
                .items_center()
                .justify_center()
                .child(div().size(px(5.5)).rounded_full().bg(accent))
                .into_any_element(),
            PlanStepKind::Failed => div()
                .size(px(14.0))
                .rounded_full()
                .border_1()
                .border_color(danger)
                .flex()
                .items_center()
                .justify_center()
                .child(Icon::new(IconName::Close).size(px(9.0)).text_color(danger))
                .into_any_element(),
            PlanStepKind::Pending => div()
                .size(px(14.0))
                .rounded(px(4.0))
                .border_1()
                .border_color(border)
                .into_any_element(),
        };
        let text_color = match kind {
            PlanStepKind::Completed => muted,
            PlanStepKind::InProgress => fg,
            PlanStepKind::Failed => danger,
            PlanStepKind::Pending => fg.opacity(0.88),
        };
        list = list.child(
            h_flex()
                .w_full()
                .items_start()
                .gap(px(9.0))
                .child(div().pt(px(3.5)).flex_shrink_0().child(icon))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .whitespace_normal()
                        .text_size(px(13.5))
                        .line_height(px(20.0))
                        .when(*kind == PlanStepKind::InProgress, |d| {
                            d.font_weight(FontWeight::MEDIUM)
                        })
                        .text_color(text_color)
                        .child(label.clone()),
                ),
        );
    }
    list.into_any_element()
}

/// Finds all non-overlapping case-insensitive occurrences of `needle_lower` inside `haystack`,
/// returning valid UTF-8 byte ranges in `haystack`.
pub fn find_case_insensitive_ranges(haystack: &str, needle_lower: &str) -> Vec<Range<usize>> {
    if haystack.is_empty() || needle_lower.is_empty() {
        return Vec::new();
    }
    let needle_chars: Vec<char> = needle_lower.chars().collect();
    if needle_chars.is_empty() {
        return Vec::new();
    }
    let mut folded: Vec<(char, usize, usize)> = Vec::with_capacity(haystack.len());
    for (byte_idx, ch) in haystack.char_indices() {
        let end_byte = byte_idx + ch.len_utf8();
        for lc in ch.to_lowercase() {
            folded.push((lc, byte_idx, end_byte));
        }
    }
    let n = needle_chars.len();
    if folded.len() < n {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut i = 0usize;
    while i + n <= folded.len() {
        if (0..n).all(|k| folded[i + k].0 == needle_chars[k]) {
            let start = folded[i].1;
            let end = folded[i + n - 1].2;
            out.push(start..end);
            i += n;
        } else {
            i += 1;
        }
    }
    out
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

struct RetainedMarkdown {
    raw_text: SharedString,
    last_find_query: Option<SharedString>,
    last_find_occurrence: Option<usize>,
    state: Entity<TextViewState>,
}

pub(super) struct SelectableMarkdownRenderInput {
    pub id: ElementId,
    pub text: SharedString,
    pub scope: SelectionScope,
    pub find_query: Option<SharedString>,
    pub active_find_occurrence: Option<usize>,
    pub on_selection_change: Option<SelectionCaptureCallback>,
}

pub(super) fn render_selectable_markdown(
    input: SelectableMarkdownRenderInput,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let SelectableMarkdownRenderInput {
        id,
        text,
        scope,
        find_query,
        active_find_occurrence,
        on_selection_change,
    } = input;
    let _ = ActiveSelectionScope::ensure(cx);
    if find_query.is_none()
        && let Some(plan) = parse_plan_checklist_markdown(text.as_str())
    {
        return scope_container(id, scope, on_selection_change)
            .w_full()
            .child(render_plan_checklist(&plan, cx))
            .into_any_element();
    }

    let state_key = SharedString::from(format!("smd-state/{id}"));
    let initial_raw = text.clone();
    let retained = window.use_keyed_state(state_key, cx, move |_, cx| {
        let processed = preprocess_chat_markdown(initial_raw.as_str());
        let state = cx.new(|cx| TextViewState::markdown(processed.as_str(), cx));
        RetainedMarkdown {
            raw_text: initial_raw,
            last_find_query: None,
            last_find_occurrence: None,
            state,
        }
    });
    let (tv_state, text_changed, find_changed) = {
        let cur = retained.read(cx);
        let text_changed = cur.raw_text != text;
        let find_changed =
            cur.last_find_query != find_query || cur.last_find_occurrence != active_find_occurrence;
        (cur.state.clone(), text_changed, find_changed)
    };
    if text_changed {
        let next_raw = text.clone();
        let processed = preprocess_chat_markdown(next_raw.as_str());
        retained.update(cx, |r, _| r.raw_text = next_raw);
        tv_state.update(cx, |state, cx| state.set_text(processed.as_str(), cx));
    }
    if text_changed || find_changed {
        let q = find_query.clone();
        let occ = active_find_occurrence;
        retained.update(cx, |r, _| {
            r.last_find_query = q.clone();
            r.last_find_occurrence = occ;
        });
        sync_markdown_find_highlights(&tv_state, q.as_deref(), occ, cx);
    }

    ActiveSelectionScope::register_view(scope, tv_state.downgrade(), cx);
    let selectable = ActiveSelectionScope::is_scope_selectable(scope, cx);
    scope_container(id, scope, on_selection_change)
        .w_full()
        .child(
            TextView::new(&tv_state)
                .selectable(selectable)
                .style(chat_text_view_style())
                .code_block_actions(|block, _, cx| {
                    render_code_block_corner(block.lang(), block.code(), cx)
                }),
        )
        .into_any_element()
}

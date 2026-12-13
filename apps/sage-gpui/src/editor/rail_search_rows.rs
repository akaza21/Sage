//! File-group headers and highlighted match rows for the Editor Search rail (`S-23`).

use gpui::{
    AnyElement, Context, FontWeight, HighlightStyle, SharedString, StyledText, div, prelude::*, px,
};
use gpui_component::{Icon, IconName, h_flex};

use crate::runtime::SearchHit;
use crate::theme::SagePalette;

use super::rail::{EditorRail, EditorRailEvent, active_tab_resource};
use super::rail_search_model::{
    SearchFileGroup, SearchJumpTarget, SearchQueryOptions, find_match_byte_range,
};

pub(super) fn render_file_group_header(
    group_idx: usize,
    group: &SearchFileGroup,
    collapsed: bool,
    palette: SagePalette,
    cx: &mut Context<EditorRail>,
) -> AnyElement {
    let key = group.key.clone();
    h_flex()
        .id(("search-file-hdr", group_idx))
        .mx_1()
        .mt_1()
        .px_2()
        .h(px(26.0))
        .gap_1p5()
        .items_center()
        .rounded(px(6.0))
        .cursor_pointer()
        .hover(move |s| s.bg(palette.row_hover))
        .on_click(cx.listener(move |this, _, _, cx| {
            this.search.toggle_file_collapsed(key.clone(), cx);
        }))
        .child(
            Icon::new(if collapsed {
                IconName::ChevronRight
            } else {
                IconName::ChevronDown
            })
            .size(px(11.0))
            .flex_shrink_0()
            .text_color(palette.text_muted),
        )
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(palette.text_primary)
                .flex_shrink_0()
                .max_w(px(160.0))
                .truncate()
                .child(group.file_name.clone()),
        )
        .when(!group.dir_path.is_empty(), |row| {
            row.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(10.5))
                    .text_color(palette.text_muted)
                    .truncate()
                    .child(group.dir_path.clone()),
            )
        })
        .when(group.dir_path.is_empty(), |row| row.child(div().flex_1()))
        .child(
            div()
                .px(px(6.0))
                .py(px(1.0))
                .rounded_full()
                .bg(palette.row_selected)
                .text_size(px(10.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(palette.text_secondary)
                .flex_shrink_0()
                .child(group.matches.len().to_string()),
        )
        .into_any_element()
}

pub(super) fn render_match_row(
    idx: usize,
    hit: &SearchHit,
    query_opts: Option<&SearchQueryOptions>,
    mono: &SharedString,
    palette: SagePalette,
    cx: &mut Context<EditorRail>,
) -> AnyElement {
    let res = hit.resource.clone();
    let line = hit.line_number;
    let jump_query = query_opts.cloned();
    let snippet = hit.preview.trim();
    let highlights = query_opts
        .and_then(|opts| find_match_byte_range(snippet, opts))
        .map(|range| {
            vec![(
                range,
                HighlightStyle {
                    color: Some(palette.accent_text),
                    background_color: Some(palette.accent_surface),
                    font_weight: Some(FontWeight::SEMIBOLD),
                    ..Default::default()
                },
            )]
        })
        .unwrap_or_default();
    let styled_snippet = StyledText::new(snippet.to_owned()).with_highlights(highlights);

    h_flex()
        .id(("search-hit", idx))
        .mx_1()
        .pl(px(16.0))
        .pr_2()
        .py(px(3.0))
        .gap_2()
        .items_center()
        .rounded(px(5.0))
        .cursor_pointer()
        .hover(move |s| s.bg(palette.row_hover))
        .on_click(cx.listener(move |this, _, _, cx| {
            let r = res.clone();
            let activated = this.state.update(cx, |st, cx| {
                st.open_file_tab(r.clone(), cx);
                active_tab_resource(st).as_ref() == Some(&r)
            });
            if activated {
                cx.emit(EditorRailEvent::JumpToMatch(SearchJumpTarget {
                    line,
                    query: jump_query.clone(),
                }));
            }
        }))
        .child(
            div()
                .w(px(38.0))
                .flex_shrink_0()
                .text_right()
                .font_family(mono.clone())
                .text_size(px(10.5))
                .text_color(palette.text_muted)
                .child(format!("L{line}")),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .font_family(mono.clone())
                .text_size(px(11.5))
                .text_color(palette.text_secondary)
                .child(styled_snippet),
        )
        .into_any_element()
}

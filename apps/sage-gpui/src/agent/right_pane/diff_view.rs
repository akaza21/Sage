//! Agent Mode right-pane diff panel (`R01–R04`): file header plus the shared Editor diff row
//! renderer, so Agent and Editor diffs render identically.

use gpui::{AnyElement, Context, IntoElement, ParentElement, Styled, div, prelude::*, px};
use gpui_component::{ActiveTheme as _, h_flex, v_flex};
use sage_domain::repository::FileChange;

use crate::agent::widgets::{OpenInEditorMode, open_in_editor_button};
use crate::editor::diff_render::{DiffListChrome, render_diff_body};
use crate::theme::SagePalette;

use super::{AgentRightPane, notice_row};

pub(super) fn render_diff_panel(
    pane: &AgentRightPane,
    changes: &[FileChange],
    expanded: bool,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let Some(ch) = changes.get(pane.selected_change_idx) else {
        return notice_row("Select a file to view its diff.", p);
    };
    let mono = cx.theme().mono_font_family.clone();
    let editor_st = pane.state.clone();
    let editor_res = ch.resource.clone();
    let refreshing = pane.is_diff_loading() && pane.diff_cache.is_some();
    let first_hunk = pane
        .diff_cache
        .as_ref()
        .and_then(|(_, r)| r.as_ref().ok())
        .and_then(|d| d.hunks.first())
        .map(|h| h.header.clone());

    let header_path = pane
        .state
        .read(cx)
        .disambiguated_resource_path(&ch.resource);
    let header = h_flex()
        .h(px(34.0))
        .flex_shrink_0()
        .items_center()
        .gap(px(8.0))
        .px(px(12.0))
        .border_b_1()
        .border_color(p.hairline)
        .font_family(mono.clone())
        .text_size(px(11.5))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(p.text_secondary)
                .child(header_path),
        )
        .when(refreshing, |d| {
            d.child(div().text_color(p.text_muted).child("Refreshing…"))
        })
        .when_some(first_hunk, |d, h| {
            d.child(
                div()
                    .text_color(p.text_muted)
                    .truncate()
                    .max_w(px(150.0))
                    .child(h),
            )
        })
        .child(open_in_editor_button(
            "rp-open-file-editor",
            Some(editor_res),
            OpenInEditorMode::Review,
            editor_st,
        ));

    let chrome = DiffListChrome {
        hscroll_id: "rp-diff-hscroll".into(),
        bg: None,
        bottom_pad: if expanded { 64.0 } else { 0.0 },
    };
    let body = render_diff_body(
        pane,
        cx.entity(),
        pane.diff_cache.as_ref().map(|(_, r)| r),
        "No diff hunks for this scope.",
        chrome,
        *p,
        mono,
    );

    v_flex()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .overflow_hidden()
        .child(header)
        .child(body)
        .into_any_element()
}

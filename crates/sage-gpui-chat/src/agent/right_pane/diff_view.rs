//! Diff panel of the expanded `Changes` lens (`R05`): file header plus the shared Editor diff row
//! renderer. Code colors are shown in the Editor only.

use gpui::{AnyElement, Context, IntoElement, ParentElement, Styled, div, prelude::*, px};
use gpui_component::{ActiveTheme as _, h_flex, v_flex};
use sage_domain::repository::FileChange;

use crate::agent::widgets::open_in_editor_button;
use sage_gpui_core::diff::diff_render::{
    DEFAULT_DIFF_LINE_HEIGHT_PX, DiffListChrome, render_patch_body_with_line_height,
};
use sage_gpui_core::loading::loading_line;
use sage_gpui_core::theme::{SagePalette, ui_px};

use super::{AgentRightPane, notice_row};

pub(super) const CODE_PX: f32 = 12.0;
pub(super) const NO_HUNKS: &str = "No diff hunks for this scope.";

pub(super) fn render_diff_panel(
    pane: &AgentRightPane,
    changes: &[FileChange],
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
        .and_then(|p| p.file_diff().hunks.first())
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
        .text_size(ui_px(11.5))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(p.text_secondary)
                .child(header_path),
        )
        .when(refreshing, |d| {
            d.child(loading_line("rp-diff-refreshing", "Refreshing…", p))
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
            editor_st,
        ));

    let chrome = DiffListChrome {
        hscroll_id: "rp-diff-hscroll".into(),
        bg: None,
        code_px: CODE_PX,
        bottom_pad: 64.0,
    };
    let body = render_patch_body_with_line_height(
        pane,
        cx.entity(),
        pane.diff_cache.as_ref().map(|(_, r)| r),
        NO_HUNKS,
        chrome,
        DEFAULT_DIFF_LINE_HEIGHT_PX,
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

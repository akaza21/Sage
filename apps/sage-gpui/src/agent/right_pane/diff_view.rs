//! Diff panel of the expanded `Changes` lens (`R05`): file header plus the shared Editor diff row
//! renderer. Code colors are shown in the Editor only.

use gpui::{AnyElement, Context, IntoElement, ParentElement, Styled, div, px};
use gpui_component::{ActiveTheme as _, h_flex, v_flex};
use sage_domain::repository::FileChange;

use crate::agent::widgets::open_in_editor_button;
use crate::editor::diff_render::{DiffListChrome, render_diff_body};
use crate::theme::SagePalette;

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
    let refreshing = pane.is_diff_loading() && pane.diff_cache.is_some();
    let diff = pane.diff_cache.as_ref().map(|(_, diff)| diff);
    let first_hunk = (diff.and_then(|diff| diff.as_ref().ok())).and_then(|diff| diff.hunks.first());
    let state = pane.state.read(cx);
    let path = state.disambiguated_resource_path(&ch.resource);
    let muted = |text: String| div().text_color(p.text_muted).child(text);
    let header = h_flex()
        .h(px(34.0))
        .flex_shrink_0()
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
                .child(path),
        )
        .children(refreshing.then(|| muted("Refreshing…".to_owned())))
        .children(first_hunk.map(|hunk| muted(hunk.header.clone()).truncate().max_w(px(150.0))))
        .child(open_in_editor_button(
            "rp-open-file-editor",
            Some(ch.resource.clone()),
            pane.state.clone(),
        ));

    let chrome = DiffListChrome {
        hscroll_id: "rp-diff-hscroll".into(),
        bg: None,
        code_px: CODE_PX,
        bottom_pad: 64.0,
    };
    let body = render_diff_body(pane, cx.entity(), diff, NO_HUNKS, chrome, *p, mono);

    v_flex()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .overflow_hidden()
        .child(header)
        .child(body)
        .into_any_element()
}

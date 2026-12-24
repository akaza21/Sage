//! Changed-file rows and the file rail of the expanded `Changes` lens (`R01`).

use gpui::{
    AnyElement, Context, Div, FontWeight, InteractiveElement, IntoElement, ParentElement, Stateful,
    StatefulInteractiveElement, Styled, div, prelude::*, px,
};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Icon, h_flex, v_flex};
use sage_domain::repository::FileChange;

use crate::file_icons::render_file_icon;
use crate::state::{WorkbenchState, git_status_badge};
use crate::theme::SagePalette;

use super::{AgentRightPane, split_path};

const FOLDER_SHRINKS_FIRST: f32 = 1000.0;

pub(super) fn render_file_list(
    pane: &AgentRightPane,
    changes: &[FileChange],
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let state = pane.state.read(cx);
    v_flex()
        .id("rp-changes-rail")
        .flex_shrink_0()
        .w(px(260.0))
        .p(px(6.0))
        .gap(px(2.0))
        .border_r_1()
        .border_color(p.hairline)
        .overflow_y_scrollbar()
        .children(changes.iter().enumerate().map(|(idx, change)| {
            file_row(idx, change, None, state, p)
                .h(px(30.0))
                .px(px(8.0))
                .rounded(px(7.0))
                .when(idx == pane.selected_change_idx, |d| d.bg(p.row_selected))
                .hover(|h| h.bg(p.row_hover))
                .on_click(cx.listener(move |pane, _, _, cx| pane.open_change(idx, None, cx)))
        }))
        .into_any_element()
}

pub(super) fn file_row(
    index: usize,
    change: &FileChange,
    chevron: Option<Icon>,
    state: &WorkbenchState,
    p: &SagePalette,
) -> Stateful<Div> {
    let path = &change.resource.relative_path;
    let (name, _) = split_path(path);
    let folder = path[..path.len() - name.len()].to_owned();
    let root = state
        .has_multiple_roots()
        .then(|| state.root_display_name(&change.resource.root_id))
        .flatten();
    let (badge, tone) = git_status_badge(&change.worktree_status, &change.index_status);
    let count = |sign: &str, lines: Option<u64>, color| {
        lines.map(|lines| {
            div()
                .flex_shrink_0()
                .text_size(px(11.0))
                .text_color(color)
                .child(format!("{sign}{lines}"))
        })
    };
    h_flex()
        .id(("rp-chg", index))
        .debug_selector(move || format!("rp-chg-{index}"))
        .w_full()
        .gap(px(8.0))
        .cursor_pointer()
        .children(chevron)
        .child(render_file_icon(path, 13.0, p))
        .child(
            div()
                .size(px(16.0))
                .flex_shrink_0()
                .rounded(px(4.0))
                .bg(p.fill_soft)
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(10.0))
                .font_weight(FontWeight::BOLD)
                .text_color(tone.color(p))
                .child(badge),
        )
        .children(root.map(|root| {
            div()
                .px(px(4.0))
                .py(px(1.0))
                .flex_shrink_0()
                .rounded(px(4.0))
                .bg(p.fill_soft)
                .text_size(px(10.0))
                .text_color(p.text_muted)
                .child(root.to_owned())
        }))
        .child(
            h_flex()
                .flex_1()
                .min_w_0()
                .text_size(px(12.5))
                .child(
                    div()
                        .min_w_0()
                        .flex_shrink(FOLDER_SHRINKS_FIRST)
                        .truncate()
                        .text_color(p.text_muted)
                        .child(folder),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(p.text_primary)
                        .child(name.to_owned()),
                ),
        )
        .children(count("+", change.additions, p.success))
        .children(count("−", change.deletions, p.danger))
}

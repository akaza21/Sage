//! Changed-file list rail and Git status badge for the `Changes` lens (`R01`).

use gpui::{
    AnyElement, Context, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, div, prelude::*, px,
};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{h_flex, v_flex};
use sage_domain::repository::FileChange;

use crate::file_icons::render_file_icon;
use crate::theme::SagePalette;

use super::{AgentRightPane, split_path};

pub(super) fn render_file_list(
    pane: &AgentRightPane,
    changes: &[FileChange],
    expanded: bool,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let mut rail = v_flex()
        .id("rp-changes-list")
        .flex_shrink_0()
        .p(px(6.0))
        .gap(px(2.0))
        .overflow_y_scrollbar()
        .when(expanded, |d| {
            d.w(px(260.0)).border_r_1().border_color(p.hairline)
        })
        .when(!expanded, |d| {
            d.max_h(px(128.0)).border_b_1().border_color(p.hairline)
        });

    for (idx, ch) in changes.iter().enumerate() {
        let (name, dir) = split_path(&ch.resource.relative_path);
        let (badge, badge_fg) = status_badge(&ch.worktree_status, &ch.index_status, p);
        let ent = cx.entity();
        rail = rail.child(
            h_flex()
                .id(("rp-chg", idx))
                .h(px(30.0))
                .px(px(8.0))
                .gap(px(8.0))
                .rounded(px(7.0))
                .cursor_pointer()
                .when(idx == pane.selected_change_idx, |d| d.bg(p.row_selected))
                .hover(|h| h.bg(p.row_hover))
                .on_click(move |_, _, cx| {
                    ent.update(cx, |t, cx| {
                        t.selected_change_idx = idx;
                        t.comment_line = None;
                        cx.notify();
                    });
                })
                .child(render_file_icon(&ch.resource.relative_path, 13.0, p))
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
                        .text_color(badge_fg)
                        .child(badge),
                )
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(5.0))
                        .overflow_hidden()
                        .child(
                            div()
                                .truncate()
                                .text_size(px(12.5))
                                .text_color(p.text_primary)
                                .child(name.to_owned()),
                        )
                        .when(!dir.is_empty(), |d| {
                            d.child(
                                div()
                                    .truncate()
                                    .text_size(px(11.0))
                                    .text_color(p.text_muted)
                                    .child(dir.to_owned()),
                            )
                        }),
                )
                .when_some(ch.additions, |d, a| {
                    d.child(
                        div()
                            .text_size(px(11.0))
                            .text_color(p.success)
                            .child(format!("+{a}")),
                    )
                })
                .when_some(ch.deletions, |d, del| {
                    d.child(
                        div()
                            .text_size(px(11.0))
                            .text_color(p.danger)
                            .child(format!("−{del}")),
                    )
                }),
        );
    }
    rail.into_any_element()
}

fn status_badge(worktree: &str, index: &str, p: &SagePalette) -> (&'static str, Hsla) {
    let letter = crate::state::git_status_letter(worktree, index);
    let color = match letter {
        "A" => p.success,
        "D" | "U" => p.danger,
        "R" | "C" => p.accent,
        _ => p.warning,
    };
    (letter, color)
}

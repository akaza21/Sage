//! Done footer (`S16–S17`) and Undo Archive banner (`S06`).

use gpui::{
    Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};

use crate::state::{ArchivedUndo, WorkbenchState};
use crate::theme::SagePalette;

use super::AgentSidebar;

pub(super) fn render_done_footer(
    state: &Entity<WorkbenchState>,
    sidebar: &Entity<AgentSidebar>,
    done_rows: &[(String, String, String)],
    expanded: bool,
    palette: SagePalette,
) -> impl IntoElement {
    let toggle_sb = sidebar.clone();
    let mut wrap = v_flex()
        .flex_shrink_0()
        .border_t_1()
        .border_color(palette.hairline)
        .py(px(6.0))
        .child(
            h_flex()
                .id("sidebar-done-toggle")
                .h(px(28.0))
                .px(px(10.0))
                .gap(px(6.0))
                .items_center()
                .rounded(px(7.0))
                .cursor_pointer()
                .hover(move |s| s.bg(palette.row_hover))
                .on_click(move |_, _, cx| {
                    toggle_sb.update(cx, |this, cx| this.toggle_done_footer(cx));
                })
                .child(
                    Icon::new(IconName::CircleCheck)
                        .size(px(13.0))
                        .text_color(palette.success),
                )
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(palette.text_secondary)
                        .child("Done"),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(palette.text_muted)
                        .child(done_rows.len().to_string()),
                )
                .child(div().flex_1())
                .child(
                    Icon::new(if expanded {
                        IconName::ChevronDown
                    } else {
                        IconName::ChevronRight
                    })
                    .size(px(11.0))
                    .text_color(palette.text_muted),
                ),
        );

    if expanded {
        let mut list = v_flex()
            .max_h(px(150.0))
            .gap(px(2.0))
            .overflow_y_scrollbar()
            .id("sidebar-done-list");
        if done_rows.is_empty() {
            list = list.child(
                div()
                    .px(px(10.0))
                    .py(px(4.0))
                    .text_xs()
                    .text_color(palette.text_muted)
                    .child("No completed chats."),
            );
        } else {
            for (cid, title, age) in done_rows {
                let reopen_st = state.clone();
                let reopen_id = cid.clone();
                list = list.child(
                    h_flex()
                        .id(SharedString::from(format!("done-row-{cid}")))
                        .h(px(28.0))
                        .pl(px(10.0))
                        .pr(px(4.0))
                        .gap(px(6.0))
                        .rounded(px(7.0))
                        .items_center()
                        .hover(move |s| s.bg(palette.row_hover))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .text_color(palette.text_muted)
                                .child(title.clone()),
                        )
                        .when(!age.is_empty(), |d| {
                            d.child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(palette.text_dim)
                                    .child(age.clone()),
                            )
                        })
                        .child(
                            Button::new(SharedString::from(format!("reopen-{cid}")))
                                .ghost()
                                .xsmall()
                                .compact()
                                .label("Reopen")
                                .on_click(move |_, _, cx| {
                                    reopen_st.update(cx, |s, cx| {
                                        s.toggle_done_chat(&reopen_id, cx);
                                    });
                                }),
                        ),
                );
            }
        }
        wrap = wrap.child(list);
    }

    wrap
}

pub(super) fn render_undo_archive_banner(
    state: &Entity<WorkbenchState>,
    undo: &ArchivedUndo,
    palette: SagePalette,
) -> impl IntoElement {
    let restore_st = state.clone();
    let dismiss_st = state.clone();
    h_flex()
        .flex_shrink_0()
        .items_center()
        .gap(px(8.0))
        .mx(px(2.0))
        .mb(px(8.0))
        .mt(px(4.0))
        .pl(px(12.0))
        .pr(px(6.0))
        .py(px(6.0))
        .rounded(px(10.0))
        .bg(palette.row_selected)
        .border_1()
        .border_color(palette.hairline_strong)
        .shadow_md()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_xs()
                .text_color(palette.text_body)
                .child(format!("Archived {}", undo.title)),
        )
        .child(
            Button::new("sidebar-undo-archive")
                .ghost()
                .xsmall()
                .label("Undo")
                .bg(palette.fill_soft)
                .on_click(move |_, _, cx| {
                    restore_st.update(cx, |s, cx| s.restore_last_archived(cx));
                }),
        )
        .child(
            Button::new("sidebar-dismiss-undo")
                .ghost()
                .xsmall()
                .compact()
                .icon(IconName::Close)
                .tooltip("Dismiss")
                .on_click(move |_, _, cx| {
                    dismiss_st.update(cx, |s, cx| {
                        s.undo_archive = None;
                        cx.notify();
                    });
                }),
        )
}

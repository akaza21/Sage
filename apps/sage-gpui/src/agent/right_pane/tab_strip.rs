//! Top tab strip for Agent Mode right pane (`R01`, `R12`).

use gpui::{
    Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::*, px,
};
use gpui_component::{Icon, IconName, h_flex};

use crate::state::{RightPaneLens, WorkbenchState};
use crate::theme::SagePalette;

use super::{AgentRightPane, icon_btn, split_path};

pub(super) fn render_tab_strip(
    pane: &AgentRightPane,
    s: &WorkbenchState,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> impl IntoElement {
    let active = s.right_pane_lens;
    let follow = s.right_pane_follow_latest;
    let expanded = s.right_pane_expanded;

    let mut pills = vec![(
        RightPaneLens::Changes,
        IconName::Replace,
        "Changes".to_owned(),
    )];
    if let Some(res) = &s.right_pane_file {
        pills.push((
            RightPaneLens::File,
            IconName::File,
            split_path(&res.relative_path).0.to_owned(),
        ));
    }
    pills.push((
        RightPaneLens::Preview,
        IconName::Globe,
        "Preview".to_owned(),
    ));
    pills.push((
        RightPaneLens::Artifacts,
        IconName::LayoutDashboard,
        "Artifacts".to_owned(),
    ));

    let mut tabs = h_flex().flex_1().min_w_0().gap(px(2.0)).overflow_hidden();
    for (lens, icon, label) in pills {
        tabs = tabs.child(render_tab_pill(
            pane,
            lens,
            icon,
            label,
            lens == active,
            p,
            cx,
        ));
    }

    let new_st = pane.state.clone();
    let follow_st = pane.state.clone();
    let exp_st = pane.state.clone();
    let new_on = active == RightPaneLens::NewTab;
    tabs = tabs.child(
        icon_btn(
            "rp-tab-new",
            IconName::Plus,
            13.0,
            if new_on { p.text_primary } else { p.text_muted },
            p.row_hover,
        )
        .when(new_on, |d| d.bg(p.row_selected))
        .on_click(move |_, _, cx| {
            new_st.update(cx, |st, cx| {
                st.right_pane_lens = RightPaneLens::NewTab;
                cx.notify();
            });
        }),
    );

    h_flex()
        .h(px(44.0))
        .flex_shrink_0()
        .items_center()
        .gap(px(4.0))
        .pl(px(8.0))
        .pr(px(6.0))
        .border_b_1()
        .border_color(p.hairline)
        .child(tabs)
        .child(
            icon_btn(
                "rp-follow-toggle",
                IconName::Eye,
                14.0,
                if follow { p.accent } else { p.text_muted },
                p.row_hover,
            )
            .on_click(move |_, _, cx| {
                follow_st.update(cx, |st, cx| {
                    st.right_pane_follow_latest = !st.right_pane_follow_latest;
                    cx.notify();
                });
            }),
        )
        .child(
            icon_btn(
                "rp-expand-toggle",
                if expanded {
                    IconName::Minimize
                } else {
                    IconName::Maximize
                },
                14.0,
                p.text_secondary,
                p.row_hover,
            )
            .on_click(move |_, _, cx| {
                exp_st.update(cx, |st, cx| {
                    st.right_pane_expanded = !st.right_pane_expanded;
                    cx.notify();
                });
            }),
        )
}

fn render_tab_pill(
    pane: &AgentRightPane,
    lens: RightPaneLens,
    icon: IconName,
    label: String,
    on: bool,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> impl IntoElement {
    let st_sel = pane.state.clone();
    let st_cls = pane.state.clone();
    let ent = cx.entity();
    let fg = if on { p.text_primary } else { p.text_muted };
    let tag = format!("rp-tab-{lens:?}");

    h_flex()
        .h(px(28.0))
        .flex_shrink_0()
        .items_center()
        .rounded(px(7.0))
        .px(px(7.0))
        .gap(px(4.0))
        .when(on, |d| d.bg(p.row_selected))
        .when(!on, |d| d.hover(|h| h.bg(p.row_hover)))
        .child(
            h_flex()
                .id(SharedString::from(tag.clone()))
                .gap(px(5.0))
                .items_center()
                .cursor_pointer()
                .on_click(move |_, _, cx| {
                    st_sel.update(cx, |st, cx| {
                        st.right_pane_lens = lens;
                        cx.notify();
                    });
                    ent.update(cx, |pane, cx| {
                        pane.open_popover = None;
                        cx.notify();
                    });
                })
                .child(Icon::new(icon).size(px(13.0)).text_color(fg))
                .child(
                    div()
                        .max_w(px(88.0))
                        .truncate()
                        .text_size(px(12.0))
                        .text_color(fg)
                        .child(label),
                ),
        )
        .when(on, |d| {
            d.child(
                div()
                    .id(SharedString::from(format!("{tag}-x")))
                    .size(px(16.0))
                    .rounded(px(4.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(|h| h.bg(p.fill_soft))
                    .on_click(move |_, _, cx| {
                        st_cls.update(cx, |st, cx| {
                            if lens == RightPaneLens::File {
                                st.right_pane_file = None;
                                st.right_pane_lens = RightPaneLens::Changes;
                            } else {
                                st.right_pane_open = false;
                                st.right_pane_expanded = false;
                            }
                            cx.notify();
                        });
                    })
                    .child(
                        Icon::new(IconName::Close)
                            .size(px(10.0))
                            .text_color(p.text_muted),
                    ),
            )
        })
}

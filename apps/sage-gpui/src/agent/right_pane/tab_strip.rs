//! Dynamic top tab strip for Agent Mode right pane (`R01`, `R12`).
//!
//! Renders only open resource tabs (no hardcoded always-present `Changes`/`Preview`/`Artifacts`
//! pills), hover-only close buttons on inactive tabs, `+` launcher toggle, conditional
//! `Follow latest` button (only when >1 tab or split chats), and maximize/restore.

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

    let mut pills = Vec::with_capacity(s.right_pane_tabs.len());
    for &lens in &s.right_pane_tabs {
        match lens {
            RightPaneLens::Changes => {
                pills.push((
                    RightPaneLens::Changes,
                    IconName::Replace,
                    "Changes".to_owned(),
                ));
            }
            RightPaneLens::File => {
                if let Some(res) = &s.right_pane_file {
                    pills.push((
                        RightPaneLens::File,
                        IconName::File,
                        split_path(&res.relative_path).0.to_owned(),
                    ));
                }
            }
            RightPaneLens::Preview => {
                let title = pane
                    .browser
                    .as_ref()
                    .and_then(|b| b.read(cx).tab_title().map(str::to_owned))
                    .unwrap_or_else(|| "Preview".to_owned());
                pills.push((RightPaneLens::Preview, IconName::Globe, title));
            }
            RightPaneLens::Artifacts => {
                pills.push((
                    RightPaneLens::Artifacts,
                    IconName::LayoutDashboard,
                    "Artifacts".to_owned(),
                ));
            }
            RightPaneLens::NewTab => {}
        }
    }

    let show_follow = pills.len() > 1 || s.split_chats.is_some();
    let is_split = s.split_chats.is_some();
    let has_open_tabs = !pills.is_empty();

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
    let close_st = pane.state.clone();
    let new_on = active == RightPaneLens::NewTab;
    let new_btn = icon_btn(
        "rp-tab-new",
        IconName::Plus,
        13.0,
        if new_on { p.text_primary } else { p.text_muted },
        p.row_hover,
    )
    .when(new_on, |d| d.bg(p.row_selected))
    .on_click(move |_, _, cx| {
        new_st.update(cx, |st, cx| {
            if st.right_pane_lens == RightPaneLens::NewTab && has_open_tabs {
                if let Some(&last) = st.right_pane_tabs.last() {
                    st.right_pane_lens = last;
                }
            } else {
                st.right_pane_lens = RightPaneLens::NewTab;
            }
            cx.notify();
        });
    });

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
        .child(new_btn)
        .when(show_follow, |bar| {
            bar.child(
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
        })
        .when(!is_split, |bar| {
            bar.child(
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
                        let next_expanded = !st.right_pane_expanded;
                        st.set_right_pane(st.right_pane_open, next_expanded, cx);
                    });
                }),
            )
        })
        .when(is_split, |bar| {
            bar.child(
                icon_btn(
                    "rp-drawer-close",
                    IconName::Close,
                    14.0,
                    p.text_secondary,
                    p.row_hover,
                )
                .on_click(move |_, _, cx| {
                    close_st.update(cx, |st, cx| {
                        st.set_right_pane(false, false, cx);
                    });
                }),
            )
        })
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
    let group_name = SharedString::from(format!("grp-{tag}"));

    h_flex()
        .id(SharedString::from(tag.clone()))
        .group(group_name.clone())
        .h(px(28.0))
        .flex_shrink_0()
        .items_center()
        .rounded(px(7.0))
        .px(px(7.0))
        .gap(px(5.0))
        .cursor_pointer()
        .when(on, |d| d.bg(p.row_selected))
        .when(!on, |d| d.hover(|h| h.bg(p.row_hover)))
        .on_click(move |_, _, cx| {
            st_sel.update(cx, |st, cx| {
                st.open_right_pane_lens(lens, cx);
            });
            ent.update(cx, |pane, cx| {
                pane.open_popover = None;
                cx.notify();
            });
        })
        .child(Icon::new(icon).size(px(13.0)).text_color(fg))
        .child(
            div()
                .max_w(px(108.0))
                .truncate()
                .text_size(px(12.0))
                .text_color(fg)
                .child(label),
        )
        .child(
            div()
                .id(SharedString::from(format!("{tag}-x")))
                .size(px(16.0))
                .rounded(px(4.0))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .when(!on, |d| {
                    d.invisible().group_hover(group_name, |s| s.visible())
                })
                .hover(|h| h.bg(p.fill_soft))
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    st_cls.update(cx, |st, cx| st.close_right_pane_tab(lens, cx));
                })
                .child(
                    Icon::new(IconName::Close)
                        .size(px(10.0))
                        .text_color(p.text_muted),
                ),
        )
}

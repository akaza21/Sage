//! Dynamic top tab strip for Agent Mode right pane (`R01`, `R12`).
//!
//! Renders only open resource tabs (no hardcoded always-present `Changes`/`Preview`/`Artifacts`
//! pills), hover-only close buttons on inactive tabs, `+` launcher toggle, conditional
//! `Follow latest` button (only when >1 tab or split chats), and maximize/restore.

use gpui::{
    Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Input;
use gpui_component::{Icon, IconName, Sizable as _, h_flex};

#[derive(Clone, Copy)]
struct RightPaneTermDrag(usize);

use crate::state::{RightPaneLens, WorkbenchState};
use crate::theme::SagePalette;

use super::AgentRightPane;
use super::header_model::{RightPaneTabSpec, build_right_pane_tabs, right_pane_toolbar_tooltips};

fn icon_for_lens(lens: RightPaneLens) -> IconName {
    match lens {
        RightPaneLens::Changes => IconName::Replace,
        RightPaneLens::Files => IconName::FolderOpen,
        RightPaneLens::Browser(_) => IconName::Globe,
        RightPaneLens::Artifacts => IconName::LayoutDashboard,
        RightPaneLens::Terminal => IconName::SquareTerminal,
        RightPaneLens::NewTab => IconName::Plus,
    }
}

pub(super) fn render_tab_strip(
    pane: &AgentRightPane,
    s: &WorkbenchState,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> impl IntoElement + use<> {
    let active = s.right_pane_lens;
    let follow = s.right_pane_follow_latest;
    let expanded = s.right_pane_expanded;
    let browser_titles: Vec<(u64, String)> = s
        .browser_tabs
        .iter()
        .map(|meta| (meta.id, pane.browser_label_for_tab(meta, cx)))
        .collect();
    let pills = build_right_pane_tabs(
        &s.right_pane_tabs,
        active,
        &browser_titles,
        pane.focus_tracker.unread_artifacts,
    );

    // S-143: Follow-latest only affects Changes diff auto-selection; hide on other tabs.
    let show_follow = active == RightPaneLens::Changes;
    let has_open_tabs = !s.right_pane_tabs.is_empty();
    let tips = right_pane_toolbar_tooltips(expanded, follow);
    let term_headers = pane.terminal_dock.read(cx).visible_tab_headers();

    let new_st = pane.state.clone();
    let follow_st = pane.state.clone();
    let exp_st = pane.state.clone();
    let close_st = pane.state.clone();
    let new_on = active == RightPaneLens::NewTab;
    let new_btn = Button::new("rp-tab-new")
        .debug_selector(|| "rp-tab-new".into())
        .ghost()
        .xsmall()
        .compact()
        .icon(IconName::Plus)
        .tooltip(tips.new_tab)
        .tooltip_show_delay(std::time::Duration::from_millis(180))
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

    let mut tabs = h_flex()
        .flex_1()
        .min_w_0()
        .items_center()
        .gap(px(3.0))
        .overflow_hidden();
    for spec in pills {
        if spec.lens == RightPaneLens::Terminal && !term_headers.is_empty() {
            for (tab_id, label, is_active_term, _ended) in &term_headers {
                tabs = tabs.child(render_terminal_tab_pill(
                    pane,
                    *tab_id,
                    label.clone(),
                    active == RightPaneLens::Terminal && *is_active_term,
                    p,
                    cx,
                ));
            }
        } else {
            tabs = tabs.child(render_tab_pill(pane, spec, p, cx));
        }
    }
    tabs = tabs.child(new_btn);

    h_flex()
        .h(px(40.0))
        .flex_shrink_0()
        .items_center()
        .gap(px(4.0))
        .pl(px(8.0))
        .pr(px(6.0))
        .border_b_1()
        .border_color(p.hairline)
        .child(tabs)
        .when(show_follow, |bar| {
            bar.child(
                Button::new("rp-follow-toggle")
                    .ghost()
                    .xsmall()
                    .compact()
                    .icon(IconName::Eye)
                    .tooltip(tips.follow)
                    .tooltip_show_delay(std::time::Duration::from_millis(180))
                    .when(follow, |b| b.text_color(p.accent))
                    .on_click(move |_, _, cx| {
                        follow_st.update(cx, |st, cx| {
                            st.right_pane_follow_latest = !st.right_pane_follow_latest;
                            cx.notify();
                        });
                    }),
            )
        })
        .child(
            Button::new("rp-expand-toggle")
                .ghost()
                .xsmall()
                .compact()
                .icon(if expanded {
                    IconName::Minimize
                } else {
                    IconName::Maximize
                })
                .tooltip(tips.expand)
                .tooltip_show_delay(std::time::Duration::from_millis(180))
                .on_click(move |_, _, cx| {
                    exp_st.update(cx, |st, cx| {
                        let next_expanded = !st.right_pane_expanded;
                        st.set_right_pane(st.right_pane_open, next_expanded, cx);
                    });
                }),
        )
        .child(
            Button::new("rp-drawer-close")
                .ghost()
                .xsmall()
                .compact()
                .icon(IconName::Close)
                .tooltip(tips.close)
                .tooltip_show_delay(std::time::Duration::from_millis(180))
                .on_click(move |_, _, cx| {
                    close_st.update(cx, |st, cx| {
                        st.set_right_pane(false, false, cx);
                    });
                }),
        )
}

fn render_tab_pill(
    pane: &AgentRightPane,
    spec: RightPaneTabSpec,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> impl IntoElement {
    let lens = spec.lens;
    let on = spec.active;
    let st_sel = pane.state.clone();
    let st_cls = pane.state.clone();
    let ent = cx.entity();
    let ent_hover = cx.entity();
    let ent_mute = cx.entity();
    let hover_browser_id = match lens {
        RightPaneLens::Browser(id) => Some(id),
        _ => None,
    };
    let audio_state = hover_browser_id.and_then(|id| {
        pane.state
            .read(cx)
            .browser_tab_meta(id)
            .filter(|m| m.audible || m.muted)
            .map(|m| (id, m.muted))
    });
    let fg = if on { p.text_primary } else { p.text_muted };
    let tag = match lens {
        RightPaneLens::Browser(id) => format!("rp-tab-browser-{id}"),
        _ => format!("rp-tab-{lens:?}"),
    };
    let group_name = SharedString::from(format!("grp-{tag}"));
    let leading_icon = Icon::new(icon_for_lens(lens))
        .size(px(13.0))
        .text_color(fg)
        .into_any_element();

    let dbg_pill = tag.clone();
    let dbg_close = format!("{tag}-x");
    h_flex()
        .id(SharedString::from(tag.clone()))
        .debug_selector(move || dbg_pill.clone())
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
        .when_some(hover_browser_id, |d, bid| {
            d.on_hover(move |hovered, _, cx| {
                ent_hover.update(cx, |pane, cx| pane.on_browser_tab_hover(bid, *hovered, cx));
            })
        })
        .on_click(move |_, _, cx| {
            st_sel.update(cx, |st, cx| {
                st.open_right_pane_lens(lens, cx);
            });
            ent.update(cx, |pane, cx| {
                pane.open_popover = None;
                if lens == RightPaneLens::Artifacts {
                    pane.focus_tracker.unread_artifacts = false;
                }
                cx.notify();
            });
        })
        .child(leading_icon)
        .child(
            div()
                .max_w(px(108.0))
                .truncate()
                .text_size(px(12.0))
                .text_color(fg)
                .child(spec.label),
        )
        .when_some(audio_state, |d, (bid, muted)| {
            d.child(super::browser_tabs::render_browser_audio_btn(
                bid, muted, ent_mute, p,
            ))
        })
        .when(spec.has_unread_badge, |d| {
            d.child(
                div()
                    .id("rp-art-unread-dot")
                    .size(px(6.0))
                    .rounded_full()
                    .flex_shrink_0()
                    .bg(p.accent),
            )
        })
        .when(spec.closable, |d| {
            d.child(
                div()
                    .id(SharedString::from(format!("{tag}-x")))
                    .debug_selector(move || dbg_close.clone())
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
                        st_cls.update(cx, |st, cx| {
                            if lens == RightPaneLens::NewTab {
                                if let Some(&last) = st.right_pane_tabs.last() {
                                    st.right_pane_lens = last;
                                    cx.notify();
                                }
                            } else {
                                st.close_right_pane_tab(lens, cx);
                            }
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

fn render_terminal_tab_pill(
    pane: &AgentRightPane,
    tab_id: usize,
    label: String,
    active: bool,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> impl IntoElement {
    let st_sel = pane.state.clone();
    let dock_sel = pane.terminal_dock.clone();
    let dock_cls = pane.terminal_dock.clone();
    let dock_drop = pane.terminal_dock.clone();
    let (renaming_id, rename_input) = pane.terminal_dock.read(cx).renaming_tab_state();
    let is_renaming = renaming_id == Some(tab_id);
    let ent = cx.entity();
    let fg = if active { p.text_primary } else { p.text_muted };
    let tag = format!("rp-tab-term-{tab_id}");
    let group_name = SharedString::from(format!("grp-{tag}"));

    let dbg_pill = tag.clone();
    h_flex()
        .id(SharedString::from(tag.clone()))
        .debug_selector(move || dbg_pill.clone())
        .group(group_name.clone())
        .h(px(28.0))
        .flex_shrink_0()
        .items_center()
        .rounded(px(7.0))
        .px(px(7.0))
        .gap(px(5.0))
        .cursor_pointer()
        .when(active, |d| d.bg(p.row_selected))
        .when(!active, |d| d.hover(|h| h.bg(p.row_hover)))
        .on_drag(RightPaneTermDrag(tab_id), |_, _, _, cx| {
            cx.new(|_| gpui::Empty)
        })
        .on_drop(move |drag: &RightPaneTermDrag, _, cx| {
            dock_drop.update(cx, |d, cx| d.reorder_tab_by_id(drag.0, tab_id, cx));
        })
        .on_click(move |ev, window, cx| {
            if ev.click_count() >= 2 {
                dock_sel.update(cx, |d, cx| d.start_rename_tab(tab_id, window, cx));
            } else {
                dock_sel.update(cx, |d, cx| d.select_tab_by_id(tab_id, window, cx));
            }
            st_sel.update(cx, |st, cx| {
                st.open_right_pane_lens(RightPaneLens::Terminal, cx);
            });
            ent.update(cx, |pane, cx| {
                pane.open_popover = None;
                cx.notify();
            });
        })
        .child(
            Icon::new(IconName::SquareTerminal)
                .size(px(13.0))
                .flex_shrink_0()
                .text_color(fg),
        )
        .child(if is_renaming {
            let dock_esc = pane.terminal_dock.clone();
            div()
                .w(px(110.0))
                .on_key_down(move |ev: &gpui::KeyDownEvent, window, cx| {
                    if ev.keystroke.key.eq_ignore_ascii_case("escape") {
                        dock_esc.update(cx, |d, cx| d.cancel_rename_tab(window, cx));
                        cx.stop_propagation();
                    }
                })
                .child(
                    Input::new(&rename_input)
                        .xsmall()
                        .appearance(false)
                        .bordered(false)
                        .text_size(px(12.0))
                        .p_0(),
                )
                .into_any_element()
        } else {
            div()
                .max_w(px(144.0))
                .truncate()
                .text_size(px(12.0))
                .text_color(fg)
                .child(label)
                .into_any_element()
        })
        .child(
            div()
                .id(SharedString::from(format!("{tag}-x")))
                .size(px(16.0))
                .rounded(px(4.0))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .when(!active, |d| {
                    d.invisible().group_hover(group_name, |s| s.visible())
                })
                .hover(|h| h.bg(p.fill_soft))
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    dock_cls.update(cx, |d, cx| d.close_tab_by_id(tab_id, cx));
                })
                .child(
                    Icon::new(IconName::Close)
                        .size(px(10.0))
                        .text_color(p.text_muted),
                ),
        )
}

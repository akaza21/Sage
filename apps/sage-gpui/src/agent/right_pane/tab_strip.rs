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
use super::header_model::{
    RightPaneTabSpec, build_right_pane_tabs, icon_for_lens, right_pane_toolbar_tooltips,
};

fn strip_icon_btn(id: &'static str, icon: IconName, tip: &'static str) -> Button {
    Button::new(id)
        .ghost()
        .xsmall()
        .compact()
        .icon(icon)
        .tooltip(tip)
        .tooltip_show_delay(std::time::Duration::from_millis(180))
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

    let (new_st, follow_st, exp_st, close_st) = (
        pane.state.clone(),
        pane.state.clone(),
        pane.state.clone(),
        pane.state.clone(),
    );
    let new_on = active == RightPaneLens::NewTab;
    let new_btn = strip_icon_btn("rp-tab-new", IconName::Plus, tips.new_tab)
        .debug_selector(|| "rp-tab-new".into())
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

    // S-029: horizontally scrollable tab strip with `+` pinned outside so the active tab scrolls
    // into view and `+` stays reachable regardless of tab count.
    let mut tabs = h_flex()
        .id("rp-tab-strip-scroll")
        .debug_selector(|| "rp-tab-strip-scroll".into())
        .flex_1()
        .min_w_0()
        .items_center()
        .gap(px(3.0))
        .overflow_x_scroll()
        .track_scroll(&pane.tab_strip_scroll);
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

    let active_pid = s.active_project.as_ref().map(|p| p.id.as_str());
    let hidden_audible_ids: Vec<u64> = s
        .browser_tabs
        .iter()
        .filter(|t| t.project_id.as_deref() != active_pid && t.audible && !t.muted)
        .map(|t| t.id)
        .collect();
    let ent_mute_hidden = cx.entity();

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
        .child(new_btn)
        .when(!hidden_audible_ids.is_empty(), |bar| {
            bar.child(super::browser_tab_ui::render_hidden_project_audio_btn(
                hidden_audible_ids.clone(),
                ent_mute_hidden.clone(),
                p,
            ))
        })
        .when(show_follow, |bar| {
            bar.child(
                strip_icon_btn("rp-follow-toggle", IconName::Eye, tips.follow)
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
            strip_icon_btn(
                "rp-expand-toggle",
                if expanded {
                    IconName::Minimize
                } else {
                    IconName::Maximize
                },
                tips.expand,
            )
            .on_click(move |_, _, cx| {
                exp_st.update(cx, |st, cx| {
                    let next_expanded = !st.right_pane_expanded;
                    st.set_right_pane(st.right_pane_open, next_expanded, cx);
                });
            }),
        )
        .child(
            strip_icon_btn("rp-drawer-close", IconName::Close, tips.close).on_click(
                move |_, _, cx| {
                    close_st.update(cx, |st, cx| st.set_right_pane(false, false, cx));
                },
            ),
        )
}

fn tab_pill_shell(
    tag: &str,
    group_name: SharedString,
    active: bool,
    p: &SagePalette,
) -> gpui::Stateful<gpui::Div> {
    let dbg = tag.to_owned();
    h_flex()
        .id(SharedString::from(dbg.clone()))
        .debug_selector(move || dbg.clone())
        .group(group_name)
        .h(px(28.0))
        .flex_shrink_0()
        .items_center()
        .rounded(px(7.0))
        .px(px(7.0))
        .gap(px(5.0))
        .cursor_pointer()
        .when(active, |d| d.bg(p.row_selected))
        .when(!active, |d| d.hover(|h| h.bg(p.row_hover)))
}

fn render_tab_pill(
    pane: &AgentRightPane,
    spec: RightPaneTabSpec,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> impl IntoElement {
    let lens = spec.lens;
    let on = spec.active;
    let (st_sel, st_cls) = (pane.state.clone(), pane.state.clone());
    let (ent, ent_hover, ent_mute, ent_pin) = (cx.entity(), cx.entity(), cx.entity(), cx.entity());
    let hover_browser_id = match lens {
        RightPaneLens::Browser(id) => Some(id),
        _ => None,
    };
    let browser_meta = hover_browser_id.and_then(|id| {
        pane.state
            .read(cx)
            .browser_tab_meta(id)
            .map(|m| (id, m.audible || m.muted, m.muted, m.loading, m.url.clone()))
    });
    let audio_state = browser_meta
        .as_ref()
        .and_then(|&(id, has_audio, muted, _, _)| has_audio.then_some((id, muted)));
    let pin_state = browser_meta.as_ref().and_then(|(id, _, _, _, url)| {
        let u = url
            .as_deref()
            .filter(|s| s.starts_with("http://") || s.starts_with("https://"))?;
        let pinned = pane
            .browsers
            .get(id)
            .is_some_and(|b| b.read(cx).is_url_pinned(u));
        Some((*id, u.to_owned(), pinned))
    });
    let fg = if on { p.text_primary } else { p.text_muted };
    let tag = match lens {
        RightPaneLens::Browser(id) => format!("rp-tab-browser-{id}"),
        _ => format!("rp-tab-{lens:?}"),
    };
    let group_name = SharedString::from(format!("grp-{tag}"));
    let leading_icon = match browser_meta.as_ref() {
        Some((bid, _, _, loading, url)) => {
            crate::browser::render_browser_tab_icon(*bid, *loading, true, url.as_deref(), fg, p)
        }
        None => Icon::new(icon_for_lens(lens))
            .size(px(13.0))
            .text_color(fg)
            .into_any_element(),
    };

    let dbg_close = format!("{tag}-x");
    let tab_bounds =
        hover_browser_id.and_then(|id| pane.browser_hover.tab_bounds.get(&id).cloned());
    tab_pill_shell(&tag, group_name.clone(), on, p)
        .relative()
        .when_some(tab_bounds, |d, cell| {
            d.child(crate::popover::bounds_tracker(cell))
        })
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
                pane.browser_hover.hovered_tab = None;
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
            d.child(super::browser_tab_ui::render_browser_audio_btn(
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
        .when_some(pin_state, |d, (bid, pin_url, is_pinned)| {
            d.child(super::browser_tab_ui::render_browser_tab_pin_btn(
                bid,
                pin_url,
                is_pinned,
                group_name.clone(),
                ent_pin,
                p,
            ))
        })
        .when(spec.closable, |d| {
            d.child(super::browser_tab_ui::tab_close_btn(
                format!("{tag}-x"),
                Some(dbg_close),
                on,
                group_name,
                p,
                move |cx| {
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
                },
            ))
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

    tab_pill_shell(&tag, group_name.clone(), active, p)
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
        .child(super::browser_tab_ui::tab_close_btn(
            format!("{tag}-x"),
            None,
            active,
            group_name,
            p,
            move |cx| dock_cls.update(cx, |d, cx| d.close_tab_by_id(tab_id, cx)),
        ))
}

//! Dynamic top tab strip for Agent Mode right pane (`R01`, `R12`).
//!
//! Renders only open resource tabs (no hardcoded always-present `Changes`/`Preview`/`Artifacts`
//! pills), hover-only close buttons on inactive tabs, `+` launcher toggle, conditional
//! `Follow latest` button (only when >1 tab or split chats), and maximize/restore.

use gpui::{
    Context, FocusHandle, InteractiveElement, IntoElement, ParentElement, Role, SharedString,
    StatefulInteractiveElement, Styled, div, hsla, prelude::*, px,
};
use gpui_component::button::Button;
use gpui_component::{Icon, IconName, h_flex};
use sage_ui_model::HarnessMark;

use super::AgentRightPane;
use super::header_model::{
    LensIcon, RightPaneTabSpec, build_right_pane_tabs, lens_icon, right_pane_toolbar_tooltips,
};
use crate::state::{RightPaneLens, WorkbenchState};
use crate::theme::{SagePalette, harness_mark};
use crate::ui::{KeyboardStop as _, Labeled as _, ghost_icon_button};

fn strip_icon_btn(id: &'static str, icon: IconName, tip: &'static str) -> Button {
    ghost_icon_button(id, icon, tip).tooltip_show_delay(std::time::Duration::from_millis(180))
}

struct SubagentTabMeta {
    mark: HarnessMark,
    tooltip: String,
    status_dot: Option<gpui::Hsla>,
}

/// Subagent tab identity mark, R1/R7 hover tooltip, and 6px status dot (running/waiting/stalled).
fn subagent_tab_meta(s: &WorkbenchState, id: u64, p: &SagePalette) -> Option<SubagentTabMeta> {
    let v = s.right_pane_subagents.get(id)?;
    let amber = hsla(0.11, 0.85, if p.is_dark { 0.64 } else { 0.42 }, 1.0);
    let status_dot = if v.stalled && v.ui_state.is_active() || v.ui_state.is_waiting() {
        Some(amber)
    } else if v.ui_state.is_running_pulse() {
        Some(p.accent)
    } else {
        None
    };
    Some(SubagentTabMeta {
        mark: v.identity.mark,
        tooltip: v.identity.tooltip_for_state(v.ui_state),
        status_dot,
    })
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
    let mut pills = build_right_pane_tabs(
        &s.right_pane_tabs,
        active,
        &browser_titles,
        pane.focus_tracker.unread_artifacts,
    );
    for pill in &mut pills {
        if let RightPaneLens::Subagent(id) = pill.lens
            && let Some(view) = s.right_pane_subagents.get(id)
        {
            pill.label.clone_from(&view.role_label);
        }
    }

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

    // S-029: tabs shrink down to `min_w(56px)` and scroll horizontally on wheel/overflow while
    // `+`, expand, and close stay pinned outside the scroll container.
    let strip_scroll = pane.tab_strip_scroll.clone();
    let mut tabs = h_flex()
        .id("rp-tab-strip-scroll")
        .debug_selector(|| "rp-tab-strip-scroll".into())
        .flex_1()
        .min_w_0()
        .items_center()
        .gap(px(3.0))
        .overflow_x_scroll()
        .track_scroll(&pane.tab_strip_scroll)
        .on_scroll(move |ev, _, cx| {
            let max_x = f32::from(strip_scroll.max_offset().x);
            if max_x <= 0.0 {
                return;
            }
            let d = ev.delta.pixel_delta(px(28.0));
            let step = if f32::from(d.x).abs() > 0.1 {
                f32::from(d.x)
            } else {
                f32::from(d.y)
            };
            let cur = f32::from(strip_scroll.offset().x);
            let next = (cur + step).clamp(-max_x, 0.0);
            strip_scroll.set_offset(gpui::point(px(next), px(0.0)));
            cx.stop_propagation();
        });
    for spec in pills {
        if spec.lens == RightPaneLens::Terminal && !term_headers.is_empty() {
            for (tab_id, label, is_active_term, _ended) in &term_headers {
                tabs = tabs.child(super::browser_tab_ui::render_terminal_tab_pill(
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

pub(super) fn tab_pill_shell(
    tag: &str,
    label: &str,
    group_name: SharedString,
    active: Option<&FocusHandle>,
    p: &SagePalette,
) -> gpui::Stateful<gpui::Div> {
    let dbg = tag.to_owned();
    h_flex()
        .id(SharedString::from(dbg.clone()))
        .debug_selector(move || dbg.clone())
        .group(group_name)
        .h(px(28.0))
        .flex_1()
        .min_w(px(56.0))
        .max_w(px(164.0))
        .overflow_hidden()
        .items_center()
        .rounded(px(7.0))
        .px(px(7.0))
        .gap(px(5.0))
        .cursor_pointer()
        .role(Role::Tab)
        .aria_label(label.to_owned())
        .aria_selected(active.is_some())
        .keyboard_stop(p)
        .map(|tab| match active {
            Some(focus) => tab.track_focus(focus).bg(p.row_selected),
            None => tab.hover(|h| h.bg(p.row_hover)),
        })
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
        pane.state.read(cx).browser_tab_meta(id).map(|m| {
            (
                id,
                m.audible || m.muted,
                m.muted,
                m.loading,
                m.url.clone(),
                m.pinned_app_id.clone(),
            )
        })
    });
    let audio_state = browser_meta
        .as_ref()
        .and_then(|&(id, has_audio, muted, _, _, _)| has_audio.then_some((id, muted)));
    let pin_state = browser_meta.as_ref().and_then(|(id, _, _, _, url, pid)| {
        let u = url
            .as_deref()
            .filter(|s| s.starts_with("http://") || s.starts_with("https://"))?;
        let matched = crate::browser::match_pinned_app(&pane.pinned_apps_cache, pid.as_deref(), u)
            .map(|app| app.id.clone());
        Some((*id, u.to_owned(), matched))
    });
    let fg = if on { p.text_primary } else { p.text_muted };
    let tag = match lens {
        RightPaneLens::Browser(id) => format!("rp-tab-browser-{id}"),
        RightPaneLens::Subagent(id) => format!("rp-tab-subagent-{id}"),
        _ => format!("rp-tab-{lens:?}"),
    };
    let group_name = SharedString::from(format!("grp-{tag}"));
    let subagent = match lens {
        RightPaneLens::Subagent(id) => subagent_tab_meta(pane.state.read(cx), id, p),
        _ => None,
    };
    let subagent_dot = subagent.as_ref().and_then(|m| m.status_dot);
    let leading_icon = match browser_meta.as_ref() {
        Some((bid, _, _, loading, url, _)) => {
            crate::browser::render_browser_tab_icon(*bid, *loading, true, url.as_deref(), fg, p)
        }
        None => match lens_icon(lens, subagent.as_ref().map(|m| m.mark)) {
            LensIcon::Mark(mark) => harness_mark(&mark, 12.0, p),
            LensIcon::Icon(icon) => Icon::new(icon)
                .size(px(13.0))
                .text_color(fg)
                .into_any_element(),
        },
    };

    let dbg_close = format!("{tag}-x");
    let focus = on.then_some(&pane.active_tab_focus);
    let tab_bounds =
        hover_browser_id.and_then(|id| pane.browser_hover.tab_bounds.get(&id).cloned());
    tab_pill_shell(&tag, &spec.label, group_name.clone(), focus, p)
        .when_some(subagent, |d, meta| d.labeled(meta.tooltip))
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
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(12.0))
                .text_color(fg)
                .child(spec.label),
        )
        .when_some(subagent_dot, |d, dot_color| {
            d.child(
                div()
                    .size(px(6.0))
                    .rounded_full()
                    .flex_shrink_0()
                    .bg(dot_color),
            )
        })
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
        .when_some(pin_state, |d, (bid, pin_url, matched_app_id)| {
            d.child(super::browser_tab_ui::render_browser_tab_pin_btn(
                bid,
                pin_url,
                matched_app_id,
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

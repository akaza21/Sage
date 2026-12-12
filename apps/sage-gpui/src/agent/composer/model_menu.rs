//! Unified `376px` Harness + Model + Thinking Effort picker (0ms optimistic switch)
//! and `300px` Context window (`% left`) breakdown popover.

use std::collections::HashSet;

use gpui::{
    AnyElement, Entity, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::*, px,
};
use gpui_component::input::{Input, InputState};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};
use sage_domain::harness::{HarnessBrand, HarnessDefinition, ModelOption};

use super::ComposerView;
use super::context_popover::{render_effort_section, render_model_footer};
use super::popovers::popover_shell;
use crate::agent::brand_color;
use crate::state::WorkbenchState;
use crate::theme::{SagePalette, harness_brand_icon};

pub(super) struct ModelMenuProps<'a> {
    pub harnesses: &'a [HarnessDefinition],
    pub selected_harness_id: Option<&'a str>,
    pub models: &'a [ModelOption],
    pub selected_model_id: Option<&'a str>,
    pub selected_effort: Option<&'a str>,
    pub starred_models: &'a HashSet<String>,
    pub filter_query: &'a str,
    pub starred_only: bool,
    pub slot_tag: &'a str,
}

fn fmt_window_hint(tokens: u32) -> String {
    if tokens >= 1_000_000 {
        format!("{}M", tokens / 1_000_000)
    } else if tokens >= 1_000 {
        format!("{}k", tokens / 1_000)
    } else {
        tokens.to_string()
    }
}

pub(super) fn render_model_popover(
    props: &ModelMenuProps<'_>,
    filter_input: &Entity<InputState>,
    palette: &SagePalette,
    state: &Entity<WorkbenchState>,
    composer: &Entity<ComposerView>,
) -> AnyElement {
    let hover = palette.row_hover;
    let slot_tag = props.slot_tag;
    let star_c = composer.clone();

    let mut strip = h_flex()
        .gap(px(3.0))
        .pb(px(6.0))
        .mb(px(6.0))
        .border_b_1()
        .border_color(palette.hairline)
        .child(
            v_flex()
                .id(SharedString::from(format!("h-tab-starred-{slot_tag}")))
                .w(px(46.0))
                .h(px(44.0))
                .items_center()
                .justify_center()
                .gap(px(3.0))
                .rounded(px(8.0))
                .cursor_pointer()
                .when(props.starred_only, |d| d.bg(palette.row_selected))
                .hover(move |s| s.bg(hover))
                .on_click(move |_, _, cx| {
                    star_c.update(cx, |c, cx| {
                        c.starred_only = !c.starred_only;
                        cx.notify();
                    });
                })
                .child(
                    Icon::new(if props.starred_only {
                        IconName::StarFill
                    } else {
                        IconName::Star
                    })
                    .size(px(13.0))
                    .text_color(if props.starred_only {
                        palette.warning
                    } else {
                        palette.text_muted
                    }),
                )
                .child(
                    div()
                        .text_size(px(10.0))
                        .text_color(if props.starred_only {
                            palette.text_primary
                        } else {
                            palette.text_muted
                        })
                        .child("Starred"),
                ),
        );

    let mut ordered: Vec<&HarnessDefinition> = props.harnesses.iter().collect();
    ordered.sort_by_key(|h| {
        let avail_rank = if h.install_state == "available" { 0 } else { 1 };
        let brand_rank = match h.brand {
            Some(HarnessBrand::Claude) => 0,
            Some(HarnessBrand::Codex) => 1,
            Some(HarnessBrand::Antigravity) => 2,
            Some(HarnessBrand::Pi) => 3,
            Some(HarnessBrand::OpenCode) => 4,
            None => 5,
        };
        (avail_rank, brand_rank)
    });

    for h in ordered.into_iter().take(5) {
        let is_sel = !props.starred_only && props.selected_harness_id == Some(h.id.as_str());
        let is_avail = h.install_state == "available";
        let short = h
            .name
            .split_whitespace()
            .next()
            .unwrap_or(&h.name)
            .to_owned();
        let st = state.clone();
        let comp = composer.clone();
        let hid = h.id.clone();
        let dot = if is_avail {
            brand_color(h.brand, palette)
        } else {
            palette.text_dim
        };
        let fg = if is_sel {
            palette.text_primary
        } else if is_avail {
            palette.text_secondary
        } else {
            palette.text_dim
        };
        strip = strip.child(
            v_flex()
                .id(SharedString::from(format!("h-tab-{slot_tag}-{}", h.id)))
                .flex_1()
                .min_w_0()
                .h(px(44.0))
                .items_center()
                .justify_center()
                .gap(px(3.0))
                .rounded(px(8.0))
                .cursor_pointer()
                .when(is_sel, |d| d.bg(palette.row_selected))
                .when(!is_avail, |d| d.opacity(0.55))
                .hover(move |s| s.bg(hover))
                .on_click(move |_, _, cx| {
                    comp.update(cx, |c, cx| {
                        c.starred_only = false;
                        cx.notify();
                    });
                    st.update(cx, |s, cx| s.select_harness_optimistic(hid.clone(), cx));
                })
                .child(harness_brand_icon(h.brand, 14.0, dot))
                .child(
                    div()
                        .max_w_full()
                        .px(px(2.0))
                        .text_size(px(10.0))
                        .text_color(fg)
                        .truncate()
                        .child(short),
                ),
        );
    }

    let needle = props.filter_query.trim().to_lowercase();
    let hid_cur = props.selected_harness_id.unwrap_or("");
    let mut list = v_flex()
        .id(SharedString::from(format!("m-list-{slot_tag}")))
        .max_h(px(210.0))
        .gap(px(1.0))
        .overflow_y_scrollbar();

    let mut shown = 0usize;
    for m in props.models {
        let starred = props
            .starred_models
            .contains(&format!("{hid_cur}:{}", m.id));
        if props.starred_only && !starred {
            continue;
        }
        if !needle.is_empty()
            && !m.name.to_lowercase().contains(&needle)
            && !m.id.to_lowercase().contains(&needle)
        {
            continue;
        }
        let is_sel = props.selected_model_id == Some(m.id.as_str());
        let st = state.clone();
        let star_st = state.clone();
        let comp = composer.clone();
        let mid = m.id.clone();
        let star_hid = hid_cur.to_owned();
        let star_mid = m.id.clone();
        shown += 1;
        list = list.child(
            h_flex()
                .id(SharedString::from(format!("m-opt-{slot_tag}-{}", m.id)))
                .h(px(30.0))
                .px(px(8.0))
                .gap(px(6.0))
                .items_center()
                .rounded(px(8.0))
                .when(is_sel, |d| d.bg(palette.fill_soft))
                .hover(move |s| s.bg(hover))
                .child(
                    h_flex()
                        .id(SharedString::from(format!("m-sel-{slot_tag}-{}", m.id)))
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .gap(px(8.0))
                        .items_center()
                        .cursor_pointer()
                        .on_click(move |_, win, cx| {
                            st.update(cx, |s, cx| s.select_model(mid.clone(), cx));
                            comp.update(cx, |c, cx| c.close_popover(win, cx));
                        })
                        .child(div().w(px(14.0)).when(is_sel, |d| {
                            d.child(
                                Icon::new(IconName::Check)
                                    .size(px(12.0))
                                    .text_color(palette.accent),
                            )
                        }))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(12.5))
                                .text_color(palette.text_primary)
                                .child(m.name.clone()),
                        )
                        .when_some(m.context_window, |row, win| {
                            row.child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(palette.text_muted)
                                    .child(fmt_window_hint(win)),
                            )
                        }),
                )
                .child(
                    h_flex()
                        .id(SharedString::from(format!("m-star-{slot_tag}-{}", m.id)))
                        .size(px(22.0))
                        .rounded(px(5.0))
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(move |s| s.bg(palette.fill_soft))
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            star_st.update(cx, |s, cx| {
                                s.toggle_star_model(&star_hid, &star_mid, cx);
                            });
                        })
                        .child(
                            Icon::new(if starred {
                                IconName::StarFill
                            } else {
                                IconName::Star
                            })
                            .size(px(11.5))
                            .text_color(if starred {
                                palette.warning
                            } else {
                                palette.text_dim
                            }),
                        ),
                ),
        );
    }
    if shown == 0 {
        list = list.child(
            div()
                .px(px(10.0))
                .py(px(8.0))
                .text_xs()
                .text_color(palette.text_muted)
                .child(if props.starred_only {
                    "No starred models for this harness yet."
                } else if props.models.is_empty() {
                    "Harness chooses its default model."
                } else {
                    "No models match your filter."
                }),
        );
    }

    let active_model = ModelOption::launched(props.models, props.selected_model_id);
    let effort_levels: Vec<String> = active_model
        .and_then(|m| m.effort_levels.clone())
        .filter(|v| !v.is_empty())
        .unwrap_or_default();

    let mut box_el = popover_shell(palette)
        .w(px(376.0))
        .max_w_full()
        .child(strip)
        .child(
            div()
                .px(px(4.0))
                .pb(px(6.0))
                .child(Input::new(filter_input).xsmall()),
        )
        .child(list);

    if !effort_levels.is_empty() {
        box_el = box_el.child(render_effort_section(
            &effort_levels,
            props.selected_effort,
            slot_tag,
            palette,
            state,
        ));
    }

    box_el
        .child(render_model_footer(slot_tag, palette, state, composer))
        .into_any_element()
}

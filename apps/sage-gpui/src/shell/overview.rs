//! Persistent non-modal `Overview` panel (`Ctrl+Alt+O`; open on launch per `Settings -> Chats`).
//!
//! Dynamically driven by real thread state:
//! 1. Agent-owned vertical `Tasks` stepper pinned at top (no manual `Steer plan` button)
//! 2. Quick surfaces (`Changes`, `Files`, `Terminal`)
//! 3. `Subagents` (clickable -> read-only subagent transcript)
//! 4. `Background Tasks`
//! 5. `Artifacts`
//! 6. `Referenced Threads` (clickable -> jump with return pill)
//! 7. Source Control (repos, branches, linked PRs).

use gpui::{
    App, Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Icon, IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use crate::state::WorkbenchState;
use crate::theme::SagePalette;

use super::overview_git::{render_artifacts_section, render_referenced_threads_section};
use super::overview_git_model::overview_git_model_for;
use super::overview_git_section::render_git_section;
use super::overview_goal::{extract_overview_goal, render_goal_section};
use super::overview_model::OverviewModel;
use super::overview_sections::{render_bg_tasks_section, render_subagents_section};
use super::overview_tasks::{render_surfaces, render_tasks_stepper};

/// Width of the compact Overview card, docked beside the transcript or floating when narrow.
pub(crate) const OVERVIEW_PANEL_W: f32 = 260.0;

/// Where the Overview card renders: docked beside a wide chat column (persistent; its `X`
/// turns Overview off) or as a floating popover when narrow (its `X` only dismisses the popover).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum OverviewSurface {
    Docked,
    Floating { max_h: f32 },
}

/// Renders the persistent, non-modal Overview card. Only the card's own bounds take pointer
/// and scroll input; docked it closes solely through its `X`, the titlebar toggle, or
/// `Ctrl+Alt+O`.
pub(crate) fn render_overview_panel(
    state: &Entity<WorkbenchState>,
    palette: SagePalette,
    surface: OverviewSurface,
    cx: &App,
) -> impl IntoElement {
    let snap = state.read(cx);
    let active_cid = snap.active_chat_id.as_deref();
    let active_chat = active_cid.and_then(|id| snap.chat_pages.get(id));
    let host_id = snap.active_host_id();
    let device_name = snap.host_display_name(&host_id);
    let host_connected = snap.is_host_connected(&host_id);
    let host_icon = if host_id.is_local() {
        AssetIcon::Laptop
    } else {
        AssetIcon::Cpu
    };
    let host_dot = if host_connected {
        palette.success
    } else {
        palette.text_dim
    };
    let model = OverviewModel::collect(snap);

    // Collect only genuinely referenced threads (e.g. fork parent), never arbitrary sibling chats.
    let mut ref_threads: Vec<(String, String, String)> = Vec::new();
    if let Some(fork_id) = active_chat.and_then(|c| c.page.forked_from.as_ref()) {
        let fid = fork_id.as_str();
        for container in snap.all_chat_containers() {
            if let Some(c) = container.rail_chats.iter().find(|c| c.id == fid) {
                let title = if c.title.trim().is_empty() {
                    "Parent thread".to_owned()
                } else {
                    c.title.clone()
                };
                ref_threads.push((container.id.clone(), c.id.clone(), title));
                break;
            }
        }
    }

    let git_model = overview_git_model_for(snap);

    let goal_view = extract_overview_goal(active_chat);
    let hover = palette.row_hover;

    let close_st = state.clone();
    v_flex()
        .id("overview-panel")
        .debug_selector(|| "overview-panel".into())
        .w(px(OVERVIEW_PANEL_W))
        .map(|d| match surface {
            OverviewSurface::Docked => d.max_h_full(),
            OverviewSurface::Floating { max_h } => d.max_h(px(max_h)).shadow_lg(),
        })
        .flex_shrink_0()
        .occlude()
        .rounded(px(12.0))
        .bg(palette.popover)
        .border_1()
        .border_color(palette.hairline_strong)
        .overflow_hidden()
        .child(
            h_flex()
                .h(px(34.0))
                .px(px(8.0))
                .gap(px(6.0))
                .flex_shrink_0()
                .items_center()
                .border_b_1()
                .border_color(palette.hairline)
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.text_muted)
                        .child("Overview"),
                )
                .child(div().flex_1().min_w(px(4.0)))
                .child(
                    h_flex()
                        .min_w_0()
                        .flex_shrink(1.0)
                        .px(px(6.0))
                        .h(px(20.0))
                        .gap(px(4.0))
                        .items_center()
                        .rounded(px(5.0))
                        .bg(palette.row_hover)
                        .child(
                            Icon::new(host_icon)
                                .size(px(11.0))
                                .flex_shrink_0()
                                .text_color(palette.text_dim),
                        )
                        .child(
                            div()
                                .size(px(5.0))
                                .rounded(px(2.5))
                                .flex_shrink_0()
                                .bg(host_dot),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(px(10.5))
                                .text_color(palette.text_muted)
                                .child(device_name.clone()),
                        ),
                )
                .child(
                    h_flex()
                        .id("overview-close-btn")
                        .debug_selector(|| "overview-close-btn".into())
                        .size(px(24.0))
                        .rounded(px(6.0))
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover))
                        .flex_shrink_0()
                        .on_click(move |_, _, cx| {
                            close_st.update(cx, |s, cx| match surface {
                                OverviewSurface::Docked => s.set_overview_open(false, cx),
                                OverviewSurface::Floating { .. } => {
                                    s.set_overview_popover_open(false, cx);
                                }
                            });
                        })
                        .child(
                            Icon::new(IconName::Close)
                                .size(px(12.0))
                                .text_color(palette.text_muted),
                        ),
                ),
        )
        .child(
            v_flex()
                .id("overview-scroll-body")
                .flex_1()
                .min_h_0()
                .overflow_y_scrollbar()
                .when_some(goal_view.as_ref(), |el, g| {
                    el.child(render_goal_section(state, g, palette))
                })
                .when(!model.plan_steps.is_empty(), |el| {
                    el.child(render_tasks_stepper(
                        state,
                        &model.plan_steps,
                        model.plan_turn_ended,
                        model.plan_proceed.as_ref(),
                        palette,
                    ))
                })
                .child(render_surfaces(
                    state,
                    model.changed_count,
                    model.command_count,
                    model.total_add,
                    model.total_del,
                    palette,
                    cx,
                ))
                .when(!model.subagents.is_empty(), |el| {
                    el.child(render_subagents_section(
                        state,
                        active_cid,
                        &model.subagents,
                        &device_name,
                        host_id,
                        host_connected,
                        palette,
                    ))
                })
                .when(!model.bg_tasks.is_empty(), |el| {
                    el.child(render_bg_tasks_section(state, &model.bg_tasks, palette))
                })
                .when(!model.artifact_rows.is_empty(), |el| {
                    el.child(render_artifacts_section(
                        state,
                        &model.artifact_rows,
                        model.artifact_count,
                        palette,
                    ))
                })
                .when(!ref_threads.is_empty(), |el| {
                    el.child(render_referenced_threads_section(
                        state,
                        &ref_threads,
                        palette,
                    ))
                })
                .child(render_git_section(state, &git_model, palette)),
        )
}

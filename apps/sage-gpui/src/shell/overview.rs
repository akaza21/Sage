//! Persistent non-modal `Overview` panel (`Ctrl+Alt+O`; open on launch per `Settings -> Chats`).
//!
//! Dynamically driven by real thread state:
//! 1. Agent-owned vertical `Tasks` stepper pinned at top (no manual `Steer plan` button)
//! 2. Quick surfaces (`Changes`, `Files`, `Terminal`)
//! 3. `Subagents` (clickable -> read-only subagent transcript)
//! 4. `Background Tasks`
//! 5. `Artifacts`
//! 6. `Referenced Threads` (clickable -> jump with return pill)
//! 7. `Git & GitHub` (repos, branches, linked PRs).

use gpui::{
    App, Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _,
    px,
};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Icon, IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use crate::state::WorkbenchState;
use crate::theme::SagePalette;

use super::overview_git::{
    render_artifacts_section, render_git_github_section, render_referenced_threads_section,
};
use super::overview_goal::{extract_overview_goal, render_goal_section};
use super::overview_model::OverviewModel;
use super::overview_sections::{render_bg_tasks_section, render_subagents_section};
use super::overview_tasks::{render_surfaces, render_tasks_stepper};

/// Width of the compact Overview card, docked beside the transcript or floating under the
/// narrow chat header's Overview toggle.
pub(crate) const OVERVIEW_PANEL_W: f32 = 260.0;

/// Where the Overview card renders: docked beside a wide chat column (persistent; its `X`
/// turns Overview off) or as a floating popover under a narrow chat's header toggle (its `X`
/// only dismisses the popover).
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
    let device_name = snap.local_device_name().to_owned();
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

    let prs = active_cid
        .and_then(|cid| snap.chat_pull_requests.get(cid))
        .map_or(&[][..], Vec::as_slice);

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
                            Icon::new(AssetIcon::Laptop)
                                .size(px(11.0))
                                .flex_shrink_0()
                                .text_color(palette.text_dim),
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
                    model.total_add,
                    model.total_del,
                    palette,
                ))
                .when(!model.subagents.is_empty(), |el| {
                    el.child(render_subagents_section(
                        state,
                        active_cid,
                        &model.subagents,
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
                .child(render_git_github_section(
                    state,
                    &snap.repositories,
                    prs,
                    snap.has_in_flight_prs_for_chat(active_cid),
                    palette,
                )),
        )
}

/// Header Overview toggle shown while the chat column is too narrow to dock Overview; it opens
/// the compact floating Overview popover anchored just below it.
pub(crate) fn render_overview_toggle(
    state: &Entity<WorkbenchState>,
    slot_tag: &str,
    count: usize,
    open: bool,
    palette: &SagePalette,
) -> impl IntoElement {
    let id = SharedString::from(format!("hdr-overview-{slot_tag}"));
    let sel = id.clone();
    let st = state.clone();
    let label = if cfg!(target_os = "macos") {
        "Overview (Cmd+Alt+O)"
    } else {
        "Overview (Ctrl+Alt+O)"
    };
    let icon = Icon::empty()
        .path("chrome/chat-resources.svg")
        .size(px(15.0))
        .text_color(palette.text_secondary);
    div()
        .relative()
        .flex_shrink_0()
        .debug_selector(move || sel.to_string())
        .child(
            crate::ui::ghost_icon_button(id, icon, label)
                .when(open, |b| b.bg(palette.row_hover))
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    let was_open = st.read(cx).overview_dock.popover_open;
                    let next = crate::popover::PopoverDismissRegistry::should_open_on_toggle(
                        "overview-popover",
                        was_open,
                        window,
                        cx,
                    );
                    st.update(cx, |s, cx| s.set_overview_popover_open(next, cx));
                }),
        )
        .when(count > 0, |wrap| {
            wrap.child(
                div()
                    .absolute()
                    .top(px(-3.0))
                    .right(px(-4.0))
                    .min_w(px(14.0))
                    .h(px(14.0))
                    .px(px(3.0))
                    .rounded_full()
                    .bg(palette.accent)
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(9.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette.text_inverse)
                    .child(count.to_string()),
            )
        })
}

//! Floating rounded dismissible `Overview` popover (`Ctrl+Alt+O`, closed by default).
//!
//! Dynamically driven by real thread state:
//! 1. Agent-owned vertical `Tasks` stepper pinned at top (no manual `Steer plan` button)
//! 2. Quick surfaces (`Changes`, `Files`, `Terminal`)
//! 3. `Subagents` (clickable -> read-only subagent transcript)
//! 4. `Background Tasks`
//! 5. `Artifacts`
//! 6. `Referenced Threads` (clickable -> jump with return pill)
//! 7. `Git & GitHub` (repos, branches, linked PRs).

use std::collections::HashSet;

use gpui::{
    AnyElement, App, ClickEvent, Entity, FontWeight, InteractiveElement as _, IntoElement,
    MouseButton, ParentElement as _, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px, relative,
};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Icon, IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_protocol::intent::SafeResourceLocation;
use sage_acp_protocol::lifecycle::ToolState;
use sage_acp_store::{ItemContent, ToolPresentation};
use sage_domain::harness::HarnessBrand;

use crate::agent::chat_pane::resolve_subagent_child_binding;
use crate::agent::transcript_format::format_work_duration;
use crate::state::{RightPaneLens, WorkbenchState};
use crate::theme::SagePalette;

use super::overview_git::{
    OverviewArtifactRow, render_artifacts_section, render_git_github_section,
    render_referenced_threads_section,
};
use super::overview_goal::{extract_overview_goal, render_goal_section};
use super::overview_sections::{
    OverviewSubagent, collect_bg_tasks, render_bg_tasks_section, render_subagents_section,
};
use super::overview_tasks::{render_surfaces, render_tasks_stepper};

pub(super) fn render_overview_scrim(
    state: &Entity<WorkbenchState>,
    palette: SagePalette,
    on_close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let dismiss_st = state.clone();
    div()
        .id("overview-scrim")
        .absolute()
        .inset_0()
        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
            dismiss_st.update(cx, |s, cx| s.dismiss_overview_for_active_turn(cx));
        })
        .child(
            div()
                .id("overview-popover-host")
                .absolute()
                .top(px(46.0))
                .right(px(12.0))
                .max_h(relative(0.84))
                .occlude()
                .child(render_overview_popover(state, palette, 520.0, on_close, cx)),
        )
        .into_any_element()
}

pub(crate) fn render_overview_popover(
    state: &Entity<WorkbenchState>,
    palette: SagePalette,
    max_h_px: f32,
    on_close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> impl IntoElement {
    let snap = state.read(cx);
    let active_cid = snap.active_chat_id.as_deref();
    let active_chat = active_cid.and_then(|id| snap.chat_pages.get(id));
    let device_name = snap.local_device_name().to_owned();

    let chat_key = active_cid.unwrap_or(crate::state::DRAFT_CHAT_KEY);
    let harness_brand: Option<HarnessBrand> = active_chat
        .and_then(|c| c.page.sessions.as_slice().last())
        .and_then(|sess| {
            snap.harnesses
                .iter()
                .find(|h| {
                    h.binding_id.as_deref() == Some(sess.binding_id.as_str())
                        || h.id == sess.binding_id.as_str()
                })
                .and_then(|h| h.brand)
        })
        .or_else(|| snap.harness_for_chat(chat_key).and_then(|h| h.brand));

    let mut plan_steps = Vec::new();
    let mut plan_turn_ended = false;
    let mut subagents: Vec<OverviewSubagent> = Vec::new();
    let mut seen_subagent_keys: HashSet<String> = HashSet::new();
    let mut touched_set: HashSet<(String, String)> = HashSet::new();

    if let Some(chat) = active_chat {
        // `page.turns` is ordered newest-first; read latest agent-owned Tasks from newest turn with a Plan.
        for turn in chat.page.turns.as_slice() {
            let turn_items = turn.items.as_slice();
            if plan_steps.is_empty() {
                for item in turn_items {
                    if let ItemContent::Plan { entries, .. } = &item.content
                        && !entries.as_slice().is_empty()
                    {
                        plan_steps = entries.as_slice().to_vec();
                        plan_turn_ended = turn.terminal_at.is_some()
                            || turn.state.is_terminal()
                            || turn.terminal_reason.is_some();
                    }
                }
            }
            for item in turn_items {
                match &item.content {
                    ItemContent::Collaboration {
                        label,
                        receiver_labels,
                        agent_key,
                        agent_keys,
                        ..
                    } => {
                        let role = receiver_labels
                            .as_slice()
                            .first()
                            .map(|r| r.as_str())
                            .unwrap_or_else(|| label.as_str())
                            .to_owned();
                        let child_id =
                            agent_key
                                .as_ref()
                                .map(|k| k.as_str().to_owned())
                                .or_else(|| {
                                    agent_keys.as_slice().first().map(|k| k.as_str().to_owned())
                                });
                        if let Some(cid) = &child_id {
                            seen_subagent_keys.insert(cid.clone());
                        }
                        seen_subagent_keys.insert(item.id.as_str().to_owned());
                        let running = item.terminal_at.is_none();
                        let dur = format_work_duration(
                            item.created_at,
                            item.terminal_at.unwrap_or(item.updated_at),
                        );
                        subagents.push(OverviewSubagent {
                            item_id: item.id.as_str().to_owned(),
                            child_thread_id: child_id,
                            role_label: role,
                            brand: harness_brand,
                            status_tag: if running {
                                "running".to_owned()
                            } else {
                                dur.unwrap_or_else(|| "done".to_owned())
                            },
                            running,
                        });
                    }
                    ItemContent::ToolCall { presentation, .. } => match presentation {
                        ToolPresentation::Subagent {
                            label, activity_id, ..
                        } => {
                            let resolved = resolve_subagent_child_binding(
                                turn_items,
                                item,
                                activity_id.as_ref(),
                                label.as_str(),
                            );
                            if let Some((col_id, child_id)) = resolved
                                && (seen_subagent_keys.contains(child_id)
                                    || seen_subagent_keys.contains(col_id))
                            {
                                continue;
                            }
                            let running = matches!(
                                item.tool_state,
                                Some(ToolState::InProgress | ToolState::Pending)
                            );
                            let dur = format_work_duration(
                                item.created_at,
                                item.terminal_at.unwrap_or(item.updated_at),
                            );
                            let (item_id, child_thread_id) = match resolved {
                                Some((col_id, child_id)) => {
                                    seen_subagent_keys.insert(child_id.to_owned());
                                    seen_subagent_keys.insert(col_id.to_owned());
                                    (col_id.to_owned(), Some(child_id.to_owned()))
                                }
                                None => (item.id.as_str().to_owned(), None),
                            };
                            subagents.push(OverviewSubagent {
                                item_id,
                                child_thread_id,
                                role_label: label.as_str().to_owned(),
                                brand: harness_brand,
                                status_tag: if running {
                                    "running".to_owned()
                                } else {
                                    dur.unwrap_or_else(|| "done".to_owned())
                                },
                                running,
                            });
                        }
                        ToolPresentation::Edit { resources, .. }
                        | ToolPresentation::Create { resources, .. }
                        | ToolPresentation::Delete { resources, .. }
                        | ToolPresentation::Move { resources, .. } => {
                            for loc in resources.as_slice() {
                                if let SafeResourceLocation::Resource { resource } = loc {
                                    touched_set.insert((
                                        resource.root_id.as_str().to_owned(),
                                        resource.relative_path.as_str().to_owned(),
                                    ));
                                }
                            }
                        }
                        _ => {}
                    },
                    _ => {}
                }
            }
        }
    }

    let active_terminals =
        if snap.overview_terminals_chat_id.as_deref() == snap.active_chat_id.as_deref() {
            snap.overview_terminals.as_slice()
        } else {
            &[]
        };
    let bg_tasks = collect_bg_tasks(active_chat, active_terminals);

    let chat_files = snap.active_chat_edited_files(false);
    let total_add: u64 = chat_files.iter().filter_map(|f| f.additions).sum();
    let total_del: u64 = chat_files.iter().filter_map(|f| f.deletions).sum();
    let changed_count = chat_files.len();
    for f in &chat_files {
        touched_set.insert((f.resource.root_id.clone(), f.resource.relative_path.clone()));
    }
    let touched_files = touched_set.len();

    let max_real_artifacts = if changed_count > 0 { 4 } else { 5 };
    let mut artifact_rows: Vec<OverviewArtifactRow> = active_chat
        .map(crate::agent::collect_chat_artifacts)
        .unwrap_or_default()
        .into_iter()
        .take(max_real_artifacts)
        .map(|a| OverviewArtifactRow {
            label: format!("{} · {}", a.kind, a.title),
            lens: RightPaneLens::Artifacts,
        })
        .collect();
    if changed_count > 0 {
        artifact_rows.push(OverviewArtifactRow {
            label: format!(
                "{changed_count} Changed {}",
                if changed_count == 1 { "File" } else { "Files" }
            ),
            lens: RightPaneLens::Changes,
        });
    }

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

    v_flex()
        .w(px(336.0))
        .max_w(relative(0.92))
        .max_h(px(max_h_px))
        .rounded(px(12.0))
        .bg(palette.popover)
        .border_1()
        .border_color(palette.hairline_strong)
        .shadow_lg()
        .overflow_hidden()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            h_flex()
                .h(px(36.0))
                .px(px(10.0))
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
                .child(div().flex_1())
                .child(
                    h_flex()
                        .px(px(6.0))
                        .h(px(20.0))
                        .gap(px(4.0))
                        .items_center()
                        .rounded(px(5.0))
                        .bg(palette.row_hover)
                        .child(
                            Icon::new(AssetIcon::Laptop)
                                .size(px(11.0))
                                .text_color(palette.text_dim),
                        )
                        .child(
                            div()
                                .text_size(px(10.5))
                                .text_color(palette.text_muted)
                                .child(device_name.clone()),
                        ),
                )
                .child(
                    h_flex()
                        .id("overview-close-btn")
                        .size(px(24.0))
                        .rounded(px(6.0))
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover))
                        .on_click(on_close)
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
                .when(!plan_steps.is_empty(), |el| {
                    el.child(render_tasks_stepper(&plan_steps, plan_turn_ended, palette))
                })
                .child(render_surfaces(
                    state,
                    changed_count,
                    total_add,
                    total_del,
                    touched_files,
                    palette,
                ))
                .when(!subagents.is_empty(), |el| {
                    el.child(render_subagents_section(
                        state, active_cid, &subagents, palette,
                    ))
                })
                .when(!bg_tasks.is_empty(), |el| {
                    el.child(render_bg_tasks_section(state, &bg_tasks, palette))
                })
                .when(!artifact_rows.is_empty(), |el| {
                    el.child(render_artifacts_section(state, &artifact_rows, palette))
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
                    palette,
                )),
        )
}

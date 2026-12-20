//! `Subagents` and `Background Tasks` sections for the floating `Overview` popover,
//! wired to real `session_surface.activities` (Claude/ACP) and `background_terminals` (Codex).

use gpui::{
    Entity, FontWeight, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _,
    px,
};
use gpui_component::tooltip::Tooltip;
use gpui_component::{Icon, IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_ui_model::{SubagentIdentity, SubagentOrigin, SubagentUiState};

use super::overview_actions::{BgTaskStopAction, execute_stop_bg_task};
use super::overview_tasks::count_pill;
use crate::agent::chat_pane::render_subagent_status_chip;
use crate::state::WorkbenchState;
use crate::theme::{MONO_FONT_FAMILY, SagePalette, harness_mark};

pub(super) struct OverviewSubagent {
    pub item_id: String,
    pub child_thread_id: Option<String>,
    pub role_label: String,
    pub identity: SubagentIdentity,
    pub ui_state: SubagentUiState,
    pub state_reason: Option<String>,
    pub stalled: bool,
    pub duration_tag: Option<String>,
}

pub(super) struct OverviewBgTask {
    pub label: String,
    pub status: String,
    pub running: bool,
    pub stop_action: Option<BgTaskStopAction>,
}

/// Collects Background Tasks strictly from real session background activities and live
/// background terminals (never ordinary foreground Execute tool calls).
pub(super) fn collect_bg_tasks(
    active_chat: Option<&crate::state::LoadedChat>,
    terminals: &[sage_acp_core::BackgroundTerminal],
) -> Vec<OverviewBgTask> {
    let mut bg_tasks = Vec::new();
    let Some(chat) = active_chat else {
        return bg_tasks;
    };
    let live_owner = chat.page.current_session_id.as_ref().and_then(|sid| {
        let epoch = chat
            .page
            .sessions
            .as_slice()
            .iter()
            .find(|s| &s.id == sid)
            .and_then(|s| s.runtime_epoch)?;
        Some((
            chat.view.project_id.as_str().to_owned(),
            chat.view.chat_id.as_str().to_owned(),
            sid.as_str().to_owned(),
            epoch,
        ))
    });
    if let Some(surface) = chat.page.session_surface.as_ref() {
        use sage_acp_protocol::intent::session_event::SessionActivityState as S;
        let mut acts: Vec<_> = surface
            .activities
            .iter()
            .filter(|a| a.kind.as_str() == "backgroundTask")
            .collect();
        acts.sort_by_key(|a| {
            if matches!(a.state, S::Running) {
                0u8
            } else {
                1u8
            }
        });
        for act in acts {
            if bg_tasks.len() >= 6 {
                break;
            }
            let running = matches!(act.state, S::Running);
            let status = act
                .progress
                .as_ref()
                .map(|p| p.as_str().to_owned())
                .unwrap_or_else(|| match act.state {
                    S::Running => "running".to_owned(),
                    S::Completed => "done".to_owned(),
                    S::Failed => "failed".to_owned(),
                    S::Cancelled => "stopped".to_owned(),
                });
            let stop_action = act
                .stoppable
                .then(|| {
                    live_owner
                        .as_ref()
                        .map(|(pid, cid, sid, epoch)| BgTaskStopAction::Activity {
                            project_id: pid.clone(),
                            chat_id: cid.clone(),
                            session_id: sid.clone(),
                            epoch: *epoch,
                            key: act.key.clone(),
                        })
                })
                .flatten();
            bg_tasks.push(OverviewBgTask {
                label: act
                    .command_line
                    .as_ref()
                    .map(|c| c.as_str())
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or(act.label.as_str())
                    .to_owned(),
                status,
                running,
                stop_action,
            });
        }
    }
    for term in terminals {
        if bg_tasks.len() >= 6 {
            break;
        }
        let stop_action =
            live_owner
                .as_ref()
                .map(|(pid, cid, sid, epoch)| BgTaskStopAction::Terminal {
                    project_id: pid.clone(),
                    chat_id: cid.clone(),
                    session_id: sid.clone(),
                    epoch: *epoch,
                    handle: term.handle.clone(),
                });
        bg_tasks.push(OverviewBgTask {
            label: term.command.clone(),
            status: "running".to_owned(),
            running: true,
            stop_action,
        });
    }
    bg_tasks
}

pub(super) fn render_subagents_section(
    state: &Entity<WorkbenchState>,
    parent_chat_id: Option<&str>,
    subagents: &[OverviewSubagent],
    palette: SagePalette,
) -> impl IntoElement {
    let hover = palette.row_hover;
    let mut sec = v_flex()
        .px(px(6.0))
        .py(px(5.0))
        .gap(px(2.0))
        .border_b_1()
        .border_color(palette.hairline)
        .child(
            h_flex()
                .h(px(22.0))
                .px(px(6.0))
                .gap(px(7.0))
                .items_center()
                .child(
                    div()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.text_muted)
                        .child("Subagents"),
                )
                .child(count_pill(subagents.len().to_string(), palette)),
        );

    for (idx, sub) in subagents.iter().take(6).enumerate() {
        let clickable = parent_chat_id.is_some() && sub.child_thread_id.is_some();
        let can_cancel =
            sub.identity.origin == SubagentOrigin::SageRun && sub.ui_state.is_active() && clickable;
        let st = state.clone();
        let pid = parent_chat_id.map(str::to_owned);
        let iid = sub.item_id.clone();
        let cid = sub.child_thread_id.clone();
        let role = sub.role_label.clone();
        let identity = sub.identity.clone();
        let ui_state = sub.ui_state;
        let state_reason = sub.state_reason.clone();
        let stalled = sub.stalled;
        let tip = sub.identity.tooltip();
        let model_badge = sub.identity.model_display_name.clone();

        let cancel_st = state.clone();
        let cancel_pid = parent_chat_id.map(str::to_owned);
        let cancel_cid = sub.child_thread_id.clone();
        sec = sec.child(
            h_flex()
                .id(SharedString::from(format!("ov-sub-{idx}")))
                .h(px(27.0))
                .px(px(6.0))
                .gap(px(5.0))
                .items_center()
                .rounded(px(7.0))
                .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                .when(clickable, |r| {
                    r.cursor_pointer()
                        .hover(move |s| s.bg(hover))
                        .on_click(move |_, _, cx| {
                            if let (Some(p), Some(c)) = (pid.clone(), cid.clone()) {
                                st.update(cx, |s, cx| {
                                    s.open_subagent(
                                        crate::state::SubagentTranscriptRequest {
                                            parent_chat_id: p,
                                            item_id: iid.clone(),
                                            child_thread_id: c,
                                            role_label: role.clone(),
                                            identity: identity.clone(),
                                            ui_state,
                                            state_reason: state_reason.clone(),
                                            stalled,
                                        },
                                        cx,
                                    );
                                });
                            }
                        })
                })
                .child(harness_mark(&sub.identity.mark, 12.5, &palette))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(12.0))
                        .text_color(palette.text_body)
                        .child(sub.role_label.clone()),
                )
                .when_some(model_badge, |r, model| {
                    r.child(
                        div()
                            .flex_shrink_0()
                            .max_w(px(72.0))
                            .truncate()
                            .h(px(16.0))
                            .px(px(4.0))
                            .rounded(px(4.0))
                            .bg(palette.fill_soft)
                            .flex()
                            .items_center()
                            .text_size(px(9.5))
                            .text_color(palette.text_muted)
                            .child(model),
                    )
                })
                .child(render_subagent_status_chip(
                    format!("ov-sub-chip-{idx}"),
                    sub.ui_state,
                    sub.state_reason.as_deref(),
                    sub.stalled,
                    sub.duration_tag.as_deref(),
                    &palette,
                ))
                .when(can_cancel, |r| {
                    r.child(
                        div()
                            .id(SharedString::from(format!("ov-sub-stop-{idx}")))
                            .px(px(5.0))
                            .h(px(18.0))
                            .rounded(px(5.0))
                            .bg(palette.fill_soft)
                            .flex()
                            .items_center()
                            .flex_shrink_0()
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover))
                            .text_size(px(9.5))
                            .text_color(palette.danger)
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(move |_, _, cx| {
                                cx.stop_propagation();
                                if let (Some(p), Some(c)) = (cancel_pid.clone(), cancel_cid.clone())
                                {
                                    cancel_st.update(cx, |s, cx| {
                                        s.cancel_delegated_subthread(&p, &c, cx);
                                    });
                                }
                            })
                            .child("Stop"),
                    )
                })
                .when(clickable, |r| {
                    r.child(
                        Icon::new(IconName::ChevronRight)
                            .size(px(11.0))
                            .text_color(palette.text_dim),
                    )
                }),
        );
    }
    sec
}

pub(super) fn render_bg_tasks_section(
    state: &Entity<WorkbenchState>,
    tasks: &[OverviewBgTask],
    palette: SagePalette,
) -> impl IntoElement {
    let hover = palette.row_hover;
    let mut sec = v_flex()
        .debug_selector(|| "ov-bg-tasks-section".into())
        .px(px(6.0))
        .py(px(5.0))
        .gap(px(2.0))
        .border_b_1()
        .border_color(palette.hairline)
        .child(
            h_flex()
                .h(px(22.0))
                .px(px(6.0))
                .gap(px(7.0))
                .items_center()
                .child(
                    div()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.text_muted)
                        .child("Background Tasks"),
                )
                .child(count_pill(tasks.len().to_string(), palette)),
        );

    for (idx, task) in tasks.iter().take(6).enumerate() {
        let stop_action = task.stop_action.clone();
        let stop_st = state.clone();
        sec = sec.child(
            h_flex()
                .h(px(26.0))
                .px(px(8.0))
                .gap(px(7.0))
                .items_center()
                .child(
                    Icon::new(AssetIcon::Terminal)
                        .size(px(12.0))
                        .text_color(palette.text_muted),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_family(MONO_FONT_FAMILY)
                        .text_size(px(11.5))
                        .text_color(palette.text_body)
                        .child(task.label.clone()),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(10.5))
                        .text_color(if task.running {
                            palette.accent_text
                        } else {
                            palette.text_dim
                        })
                        .child(task.status.clone()),
                )
                .when_some(stop_action, |row, action| {
                    row.child(
                        div()
                            .id(SharedString::from(format!("ov-bg-stop-{idx}")))
                            .px(px(6.0))
                            .h(px(19.0))
                            .rounded(px(5.0))
                            .bg(palette.fill_soft)
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover))
                            .text_size(px(10.0))
                            .text_color(palette.danger)
                            .on_click(move |_, _, cx| {
                                execute_stop_bg_task(&stop_st, action.clone(), cx);
                            })
                            .child("Stop"),
                    )
                }),
        );
    }
    sec
}

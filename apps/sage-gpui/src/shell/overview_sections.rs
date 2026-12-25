//! `Subagents` and `Background Tasks` sections for `Overview`,
//! wired to real `session_surface.activities` (Claude/ACP) and `background_terminals` (Codex).

#[path = "overview_subagents.rs"]
mod overview_subagents;
pub(super) use overview_subagents::render_subagents_section;

use gpui::{
    Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, div, px,
};
use gpui_component::{Icon, h_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_ui_model::{SubagentIdentity, SubagentUiState};

use super::overview_actions::{BgTaskStopAction, execute_stop_bg_task};
use super::overview_parts::{counted_section, row_label, small_button};
use crate::state::WorkbenchState;
use crate::theme::{MONO_FONT_FAMILY, SagePalette};

#[derive(PartialEq)]
pub(super) struct OverviewSubagent {
    pub item_id: String,
    pub child_thread_id: Option<String>,
    pub role_label: String,
    pub identity: SubagentIdentity,
    pub ui_state: SubagentUiState,
    pub state_reason: Option<String>,
    pub stalled: bool,
    pub duration_tag: Option<String>,
    pub is_shared_write: bool,
}

#[derive(PartialEq)]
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

pub(super) fn render_bg_tasks_section(
    state: &Entity<WorkbenchState>,
    tasks: &[OverviewBgTask],
    palette: SagePalette,
) -> impl IntoElement {
    let rows = tasks.iter().take(6).enumerate().map(|(idx, task)| {
        let stop = task.stop_action.clone().map(|action| {
            let state = state.clone();
            small_button(format!("ov-bg-stop-{idx}"), "Stop", palette)
                .bg(palette.fill_soft)
                .text_size(px(10.0))
                .text_color(palette.danger)
                .on_click(move |_, _, cx| execute_stop_bg_task(&state, action.clone(), cx))
        });
        h_flex()
            .h(px(26.0))
            .px(px(8.0))
            .gap(px(7.0))
            .child(
                Icon::new(AssetIcon::Terminal)
                    .size(px(12.0))
                    .text_color(palette.text_muted),
            )
            .child(
                row_label(task.label.clone(), palette)
                    .font_family(MONO_FONT_FAMILY)
                    .text_size(px(11.5)),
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
            .children(stop)
    });
    counted_section("Background Tasks", tasks.len(), palette)
        .debug_selector(|| "ov-bg-tasks-section".into())
        .children(rows)
}

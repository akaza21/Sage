//! `Subagents` and `Background Tasks` sections for `Overview`,
//! wired to real `session_surface.activities` (Claude/ACP) and `background_terminals` (Codex).

#[path = "overview_subagents.rs"]
mod overview_subagents;
pub(super) use overview_subagents::render_subagents_section;

use gpui::{
    Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, px, relative,
};
use gpui_component::h_flex;
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_core::BackgroundTerminal;
use sage_acp_protocol::intent::session_event::SessionActivityState as ActivityState;
use sage_ui_model::{SubagentIdentity, SubagentUiState};

use super::overview_actions::{BgTaskStopAction, execute_stop_bg_task};
use super::overview_parts::{counted_section, row_label, small_button};
use crate::state::{LoadedChat, WorkbenchState};
use crate::theme::{MONO_FONT_FAMILY, SagePalette, ui_px};
use crate::ui::{tinted_icon, words};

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

const MAX_BG_TASKS: usize = 6;

fn on_one_line(command: &str) -> String {
    command.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Collects Background Tasks strictly from real session background activities and live
/// background terminals (never ordinary foreground Execute tool calls).
pub(super) fn collect_bg_tasks(
    chat: &LoadedChat,
    terminals: &[BackgroundTerminal],
) -> Vec<OverviewBgTask> {
    let owner = chat.page.current_owner();
    let surface = chat.page.session_surface.as_ref();
    let mut activities: Vec<_> = (surface.into_iter())
        .flat_map(|surface| surface.activities.iter())
        .filter(|activity| activity.kind.as_str() == "backgroundTask")
        .collect();
    activities.sort_by_key(|activity| activity.state != ActivityState::Running);
    let activities = activities.into_iter().map(|activity| {
        let status = match activity.state {
            ActivityState::Running => {
                (activity.progress.as_ref()).map_or("running", |progress| progress.as_str())
            }
            ActivityState::Completed => "done",
            ActivityState::Failed => "failed",
            ActivityState::Cancelled => "stopped",
        };
        let command = activity.command_line.as_ref().map(|line| line.as_str());
        let command = command.filter(|line| !line.trim().is_empty());
        let owner = owner.clone().filter(|_| activity.stoppable);
        OverviewBgTask {
            label: on_one_line(command.unwrap_or(activity.label.as_str())),
            status: status.to_owned(),
            running: activity.state == ActivityState::Running,
            stop_action: owner.map(|owner| BgTaskStopAction::Activity(owner, activity.key.clone())),
        }
    });
    let terminals = terminals.iter().map(|terminal| OverviewBgTask {
        label: on_one_line(&terminal.command),
        status: "running".to_owned(),
        running: true,
        stop_action: (owner.clone())
            .map(|owner| BgTaskStopAction::Terminal(owner, terminal.handle.clone())),
    });
    activities.chain(terminals).take(MAX_BG_TASKS).collect()
}

pub(super) fn render_bg_tasks_section(
    state: &Entity<WorkbenchState>,
    tasks: &[OverviewBgTask],
    palette: SagePalette,
) -> Option<impl IntoElement + use<>> {
    let rows = tasks.iter().enumerate().map(|(idx, task)| {
        let stop = task.stop_action.clone().map(|action| {
            let state = state.clone();
            let name = format!("Stop {}", task.label);
            small_button(format!("ov-bg-stop-{idx}"), "Stop", name, palette)
                .bg(palette.fill_soft)
                .text_size(ui_px(10.0))
                .text_color(palette.danger)
                .on_click(move |_, _, cx| execute_stop_bg_task(&state, action.clone(), cx))
        });
        let status_color = if task.running {
            palette.accent_text
        } else {
            palette.text_dim
        };
        h_flex()
            .h(px(26.0))
            .px(px(8.0))
            .gap(px(7.0))
            .child(tinted_icon(AssetIcon::Terminal, 12.0, palette.text_muted))
            .child(
                row_label(task.label.clone(), palette)
                    .font_family(MONO_FONT_FAMILY)
                    .text_size(ui_px(11.5)),
            )
            .child(
                words(10.5, status_color, task.status.clone())
                    .debug_selector(move || format!("ov-bg-status-{idx}"))
                    .flex_shrink_0()
                    .max_w(relative(0.4))
                    .truncate(),
            )
            .children(stop)
    });
    let section = counted_section("Background Tasks", tasks.len(), rows, palette)?;
    Some(section.debug_selector(|| "ov-bg-tasks-section".into()))
}

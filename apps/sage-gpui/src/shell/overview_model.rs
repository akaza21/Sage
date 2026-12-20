//! Real-time Overview data model shared by the Overview panel sections.
//!
//! Every harness (Claude `TodoWrite`/`TaskCreate`/`TaskUpdate`, Codex `turn/plan/updated`, Pi,
//! and ACP `plan`) normalizes into `ItemContent::Plan`, and subagents into `Collaboration` /
//! `ToolPresentation::Subagent`, so the model reads the projected page and never inspects
//! ordinary foreground tool calls (`Read`/`Grep`/`Bash`).

use std::collections::HashSet;

use sage_acp_store::{
    ItemContent, PlanEntry, PlanEntryState, SubagentPresentationOrigin, ToolPresentation,
};
use sage_ui_model::{
    HarnessMark, IdentitySource, SubagentIdentity, SubagentOrigin, SubagentUiState,
};

use super::overview_git::OverviewArtifactRow;
use super::overview_sections::{OverviewBgTask, OverviewSubagent, collect_bg_tasks};
use crate::agent::chat_pane::resolve_subagent_child_binding;
use crate::agent::transcript_format::{
    PlanProceedGate, build_plan_proceed_prompt, format_work_duration, should_show_plan_proceed,
    turn_work_bounds,
};
use crate::state::{LoadedChat, WorkbenchState};

/// Maximum real artifact rows shown in Overview's `Artifacts` section.
const MAX_ARTIFACT_ROWS: usize = 5;

/// `Proceed` target for a plan whose latest turn completed cleanly with steps remaining.
pub(super) struct PlanProceed {
    pub chat_id: String,
    pub prompt: String,
}

#[derive(Default)]
pub(super) struct OverviewModel {
    pub plan_steps: Vec<PlanEntry>,
    pub plan_turn_ended: bool,
    pub plan_proceed: Option<PlanProceed>,
    pub subagents: Vec<OverviewSubagent>,
    pub bg_tasks: Vec<OverviewBgTask>,
    pub artifact_rows: Vec<OverviewArtifactRow>,
    pub artifact_count: usize,
    pub changed_count: usize,
    pub total_add: u64,
    pub total_del: u64,
}

impl OverviewModel {
    pub(super) fn collect(snap: &WorkbenchState) -> Self {
        let active_cid = snap.active_chat_id.as_deref();
        let Some(chat) = active_cid.and_then(|id| snap.chat_pages.get(id)) else {
            return Self::default();
        };
        let mut model = Self::default();
        model.collect_plan(chat);
        model.subagents = collect_subagents(snap, chat);
        let terminals = if snap.overview_terminals_chat_id.as_deref() == active_cid {
            snap.overview_terminals.as_slice()
        } else {
            &[]
        };
        model.bg_tasks = collect_bg_tasks(Some(chat), terminals);

        let files = snap.active_chat_edited_files(false);
        model.total_add = files.iter().filter_map(|f| f.additions).sum();
        model.total_del = files.iter().filter_map(|f| f.deletions).sum();
        model.changed_count = files.len();

        let catalog = snap.active_chat_artifact_catalog();
        model.artifact_count = catalog.len();
        model.artifact_rows = catalog
            .into_iter()
            .take(MAX_ARTIFACT_ROWS)
            .map(|a| OverviewArtifactRow {
                label: format!("{} · {}", a.kind, a.title),
                artifact_id: a.id,
            })
            .collect();
        model
    }

    /// Reads agent-owned Tasks from the newest turn carrying a non-empty Plan (`page.turns` is
    /// newest-first) and gates `Proceed` exactly like the former transcript plan bar did.
    fn collect_plan(&mut self, chat: &LoadedChat) {
        let turns = chat.page.turns.as_slice();
        let Some((idx, turn, entries)) = turns.iter().enumerate().find_map(|(idx, turn)| {
            turn.items
                .as_slice()
                .iter()
                .rev()
                .find_map(|item| match &item.content {
                    ItemContent::Plan { entries, .. } if !entries.as_slice().is_empty() => {
                        Some((idx, turn, entries.as_slice()))
                    }
                    _ => None,
                })
        }) else {
            return;
        };
        self.plan_steps = entries.to_vec();
        self.plan_turn_ended = turn.terminal_at.is_some()
            || turn.state.is_terminal()
            || turn.terminal_reason.is_some();
        let vm = chat.view.turns.iter().find(|vm| vm.id == turn.id);
        let done = entries
            .iter()
            .filter(|e| e.state == PlanEntryState::Completed)
            .count();
        let show = should_show_plan_proceed(PlanProceedGate {
            is_latest_turn: idx == 0,
            chat_running: chat.view.cancellable_turn_id.is_some(),
            vm_failed: vm.is_some_and(|v| v.failed),
            vm_stopped: vm.is_some_and(|v| v.stopped),
            has_failure_item: vm.is_some_and(|v| v.failure_item_id.is_some()),
            turn_state: turn.state,
            has_terminal_reason: turn.terminal_reason.is_some(),
            done,
            total: entries.len(),
        });
        self.plan_proceed = show.then(|| PlanProceed {
            chat_id: chat.view.chat_id.as_str().to_owned(),
            prompt: build_plan_proceed_prompt(entries),
        });
    }
}

fn collect_subagents(snap: &WorkbenchState, chat: &LoadedChat) -> Vec<OverviewSubagent> {
    let parent_cid = chat.view.chat_id.as_str();
    let mut subagents = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    // Sage-run children from bounded Rust/SQLite query (refreshed on SubthreadsChanged).
    for row in snap.delegated_subthreads_for(parent_cid) {
        seen.insert(row.subthread_id.clone());
        let identity = snap.resolve_sagerun_subagent_identity(row);
        let ui_state =
            SubagentUiState::from_sagerun(row.state.as_str(), row.wait_reason.map(|w| w.as_str()));
        let is_shared_write = row.workspace_mode == "shared"
            && !matches!(row.access_mode.as_str(), "readOnly" | "plan");
        subagents.push(OverviewSubagent {
            item_id: row.subthread_id.clone(),
            child_thread_id: Some(row.subthread_id.clone()),
            role_label: row.title.clone(),
            identity,
            ui_state,
            state_reason: row.state_reason.clone(),
            stalled: row.stalled,
            duration_tag: None,
            is_shared_write,
        });
    }

    for turn in chat.page.turns.as_slice() {
        let turn_items = turn.items.as_slice();
        for item in turn_items {
            let (start, end) = turn_work_bounds(item.created_at, item.terminal_at, item.updated_at);
            let dur = format_work_duration(start, end);
            match &item.content {
                ItemContent::Collaboration {
                    label,
                    receiver_labels,
                    agent_key,
                    agent_keys,
                    agent_states,
                    model,
                    reasoning_effort,
                    ..
                } => {
                    let role = receiver_labels
                        .as_slice()
                        .first()
                        .map_or_else(|| label.as_str(), |r| r.as_str())
                        .to_owned();
                    let child_id = agent_key
                        .as_ref()
                        .or_else(|| agent_keys.as_slice().first())
                        .map(|k| k.as_str().to_owned());
                    if child_id.as_deref().is_some_and(|cid| seen.contains(cid)) {
                        continue;
                    }
                    if let Some(cid) = &child_id {
                        seen.insert(cid.clone());
                    }
                    seen.insert(item.id.as_str().to_owned());
                    let raw_state = child_id
                        .as_deref()
                        .and_then(|cid| {
                            agent_states
                                .as_slice()
                                .iter()
                                .find(|(k, _)| k.as_str() == cid)
                                .map(|(_, st)| st.as_str())
                        })
                        .or_else(|| agent_states.as_slice().first().map(|(_, st)| st.as_str()));
                    let ui_state = SubagentUiState::from_native(
                        raw_state,
                        item.tool_state,
                        Some(item.lifecycle),
                    );
                    let identity = snap.resolve_native_subagent_identity(
                        Some(parent_cid),
                        Some(item.session_id.as_str()),
                        None,
                        model.as_ref().map(|m| m.as_str()),
                        reasoning_effort.as_ref().map(|e| e.as_str()),
                    );
                    subagents.push(OverviewSubagent {
                        item_id: item.id.as_str().to_owned(),
                        child_thread_id: child_id,
                        role_label: role,
                        identity,
                        ui_state,
                        state_reason: None,
                        stalled: false,
                        duration_tag: dur,
                        is_shared_write: false,
                    });
                }
                ItemContent::ToolCall {
                    presentation:
                        ToolPresentation::Subagent {
                            label,
                            activity_id,
                            origin,
                            ..
                        },
                    ..
                } => {
                    if *origin == SubagentPresentationOrigin::SageRun {
                        let cid = activity_id.as_ref().map(|a| a.as_str());
                        if cid.is_some_and(|id| seen.contains(id)) {
                            continue;
                        }
                        if let Some(id) = cid {
                            seen.insert(id.to_owned());
                        }
                        subagents.push(OverviewSubagent {
                            item_id: item.id.as_str().to_owned(),
                            child_thread_id: cid.map(str::to_owned),
                            role_label: label.as_str().to_owned(),
                            identity: SubagentIdentity {
                                harness_id: None,
                                mark: HarnessMark::from_harness(None, label.as_str(), None),
                                harness_display_name: "Sub-agent".to_owned(),
                                model_id: None,
                                model_display_name: None,
                                effort: None,
                                source: IdentitySource::Requested,
                                origin: SubagentOrigin::SageRun,
                            },
                            ui_state: SubagentUiState::Unknown,
                            state_reason: None,
                            stalled: false,
                            duration_tag: dur,
                            is_shared_write: false,
                        });
                        continue;
                    }
                    let resolved = resolve_subagent_child_binding(
                        turn_items,
                        item,
                        activity_id.as_ref(),
                        label.as_str(),
                    );
                    if let Some((col_id, child_id)) = resolved
                        && (seen.contains(child_id) || seen.contains(col_id))
                    {
                        continue;
                    }
                    let (item_id, child_thread_id) = match resolved {
                        Some((col_id, child_id)) => {
                            seen.insert(child_id.to_owned());
                            seen.insert(col_id.to_owned());
                            (col_id.to_owned(), Some(child_id.to_owned()))
                        }
                        None => (item.id.as_str().to_owned(), None),
                    };
                    let identity = snap.resolve_native_subagent_identity(
                        Some(parent_cid),
                        Some(item.session_id.as_str()),
                        None,
                        None,
                        None,
                    );
                    subagents.push(OverviewSubagent {
                        item_id,
                        child_thread_id,
                        role_label: label.as_str().to_owned(),
                        identity,
                        ui_state: SubagentUiState::from_native(
                            None,
                            item.tool_state,
                            Some(item.lifecycle),
                        ),
                        state_reason: None,
                        stalled: false,
                        duration_tag: dur,
                        is_shared_write: false,
                    });
                }
                _ => {}
            }
        }
    }
    subagents
}

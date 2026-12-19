//! Real-time Overview data model shared by the Overview panel and every Overview badge
//! (titlebar + narrow chat header), so the panel and its count can never disagree.
//!
//! Every harness (Claude `TodoWrite`/`TaskCreate`/`TaskUpdate`, Codex `turn/plan/updated`, Pi,
//! and ACP `plan`) normalizes into `ItemContent::Plan`, and subagents into `Collaboration` /
//! `ToolPresentation::Subagent`, so the model reads the projected page and never inspects
//! ordinary foreground tool calls (`Read`/`Grep`/`Bash`).

use std::collections::HashSet;

use sage_acp_protocol::lifecycle::{ServerRequestState, ToolState};
use sage_acp_store::{ItemContent, PlanEntry, PlanEntryState, ToolPresentation};
use sage_domain::harness::HarnessBrand;

use super::overview_git::OverviewArtifactRow;
use super::overview_sections::{OverviewBgTask, OverviewSubagent, collect_bg_tasks};
use crate::agent::chat_pane::resolve_subagent_child_binding;
use crate::agent::transcript_format::{
    PlanProceedGate, build_plan_proceed_prompt, format_work_duration, should_show_plan_proceed,
    turn_work_bounds,
};
use crate::state::{LoadedChat, WorkbenchState};

/// Overview rows shown for real artifacts (the changed-files row takes the last slot).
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
    pub pending_approvals: usize,
    pub pr_count: usize,
}

impl OverviewModel {
    pub(super) fn collect(snap: &WorkbenchState) -> Self {
        let active_cid = snap.active_chat_id.as_deref();
        let Some(chat) = active_cid.and_then(|id| snap.chat_pages.get(id)) else {
            return Self::default();
        };
        let mut model = Self::default();
        model.collect_plan(chat);
        model.subagents = collect_subagents(chat, chat_harness_brand(snap, chat));
        model.pending_approvals = chat
            .page
            .turns
            .as_slice()
            .iter()
            .flat_map(|t| t.items.as_slice())
            .filter(|item| {
                matches!(
                    item.content,
                    ItemContent::PermissionRequest {
                        state: ServerRequestState::Received | ServerRequestState::Asked,
                        ..
                    }
                )
            })
            .count();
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
        let shown = if model.changed_count > 0 {
            MAX_ARTIFACT_ROWS - 1
        } else {
            MAX_ARTIFACT_ROWS
        };
        model.artifact_rows = catalog
            .into_iter()
            .take(shown)
            .map(|a| OverviewArtifactRow {
                label: format!("{} · {}", a.kind, a.title),
                artifact_id: Some(a.id),
            })
            .collect();
        if model.changed_count > 0 {
            let n = model.changed_count;
            model.artifact_rows.push(OverviewArtifactRow {
                label: format!("{n} Changed {}", if n == 1 { "File" } else { "Files" }),
                artifact_id: None,
            });
        }
        model.pr_count = active_cid
            .and_then(|cid| snap.chat_pull_requests.get(cid))
            .map_or(0, Vec::len);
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

    /// Meaningful real-time units of work: pending approvals, live or awaiting-`Proceed` plan
    /// steps, running subagents and background tasks, artifacts, changed files, and linked PRs.
    /// A freshly started (thinking) turn with none of these counts `0`.
    pub(super) fn unit_count(&self) -> usize {
        let open_steps = if !self.plan_turn_ended || self.plan_proceed.is_some() {
            self.plan_steps
                .iter()
                .filter(|s| {
                    matches!(
                        s.state,
                        PlanEntryState::Pending | PlanEntryState::InProgress
                    )
                })
                .count()
        } else {
            0
        };
        self.pending_approvals
            + open_steps
            + self.subagents.iter().filter(|s| s.running).count()
            + self.bg_tasks.iter().filter(|t| t.running).count()
            + self.artifact_count
            + self.changed_count
            + self.pr_count
    }
}

/// Live Overview badge count for the active chat (titlebar and narrow chat-header toggle).
pub fn overview_unit_count(snap: &WorkbenchState) -> usize {
    OverviewModel::collect(snap).unit_count()
}

fn chat_harness_brand(snap: &WorkbenchState, chat: &LoadedChat) -> Option<HarnessBrand> {
    chat.page
        .sessions
        .as_slice()
        .last()
        .and_then(|sess| {
            snap.harnesses
                .iter()
                .find(|h| {
                    h.binding_id.as_deref() == Some(sess.binding_id.as_str())
                        || h.id == sess.binding_id.as_str()
                })
                .and_then(|h| h.brand)
        })
        .or_else(|| {
            snap.harness_for_chat(chat.view.chat_id.as_str())
                .and_then(|h| h.brand)
        })
}

fn subagent_status(running: bool, start: i64, end: i64) -> String {
    if running {
        "running".to_owned()
    } else {
        format_work_duration(start, end).unwrap_or_else(|| "done".to_owned())
    }
}

fn collect_subagents(chat: &LoadedChat, brand: Option<HarnessBrand>) -> Vec<OverviewSubagent> {
    let mut subagents = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for turn in chat.page.turns.as_slice() {
        let turn_items = turn.items.as_slice();
        for item in turn_items {
            let (start, end) = turn_work_bounds(item.created_at, item.terminal_at, item.updated_at);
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
                        .map_or_else(|| label.as_str(), |r| r.as_str())
                        .to_owned();
                    let child_id = agent_key
                        .as_ref()
                        .or_else(|| agent_keys.as_slice().first())
                        .map(|k| k.as_str().to_owned());
                    if let Some(cid) = &child_id {
                        seen.insert(cid.clone());
                    }
                    seen.insert(item.id.as_str().to_owned());
                    let running = item.terminal_at.is_none();
                    subagents.push(OverviewSubagent {
                        item_id: item.id.as_str().to_owned(),
                        child_thread_id: child_id,
                        role_label: role,
                        brand,
                        status_tag: subagent_status(running, start, end),
                        running,
                    });
                }
                ItemContent::ToolCall {
                    presentation:
                        ToolPresentation::Subagent {
                            label, activity_id, ..
                        },
                    ..
                } => {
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
                    let running = matches!(
                        item.tool_state,
                        Some(ToolState::InProgress | ToolState::Pending)
                    );
                    let (item_id, child_thread_id) = match resolved {
                        Some((col_id, child_id)) => {
                            seen.insert(child_id.to_owned());
                            seen.insert(col_id.to_owned());
                            (col_id.to_owned(), Some(child_id.to_owned()))
                        }
                        None => (item.id.as_str().to_owned(), None),
                    };
                    subagents.push(OverviewSubagent {
                        item_id,
                        child_thread_id,
                        role_label: label.as_str().to_owned(),
                        brand,
                        status_tag: subagent_status(running, start, end),
                        running,
                    });
                }
                _ => {}
            }
        }
    }
    subagents
}

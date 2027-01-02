//! Real-time Overview data model shared by the Overview panel sections.
//!
//! Every harness (Claude `TodoWrite`/`TaskCreate`/`TaskUpdate`, Codex `turn/plan/updated`, Pi,
//! and ACP `plan`) normalizes into `ItemContent::Plan`, and subagents into `Collaboration` /
//! `ToolPresentation::Subagent`, so the model reads the projected page and never inspects
//! ordinary foreground tool calls (`Read`/`Grep`/`Bash`).

use std::collections::HashSet;

use sage_acp_protocol::intent::session_event::SessionActivityState;
use sage_acp_store::{ItemContent, PlanEntry, PlanEntryState};
use sage_domain::harness::HarnessBrand;
use sage_ui_model::{
    HarnessMark, IdentitySource, SubagentIdentity, SubagentOrigin, SubagentUiState,
    TranscriptSubagent, add_older_subagents, is_user_prompt, transcript_subagents,
};

use super::overview_git::OverviewArtifactRow;
use super::overview_goal::{OverviewGoalView, extract_overview_goal};
use super::overview_sections::{OverviewBgTask, OverviewSubagent, collect_bg_tasks};
use crate::agent::artifact_surface::{ArtifactOrigin, artifact_kind_icon};
use crate::agent::transcript_format::{
    PlanProceedGate, build_plan_proceed_prompt, should_show_plan_proceed, work_time,
};
use crate::agent::{binding_brand, chat_brands, chat_context_usage, resolve_chat_brand};
use sage_gpui_core::shell_shared::overview_git_model::{OverviewGitModel, overview_git_model_for};
use sage_gpui_core::state::{LoadedChat, WorkbenchState};
use sage_gpui_core::surface_shared::provider_usage::{ProviderUsage, provider_usage};
use sage_gpui_core::surface_shared::quota_ring::QUOTA_RING_BRANDS;
use sage_gpui_core::theme::shows_context_usage;

/// Maximum real artifact rows shown in Overview's `Artifacts` section.
const MAX_ARTIFACT_ROWS: usize = 5;

#[derive(PartialEq)]
pub(super) struct ContextUsed {
    pub pct: u8,
    pub tokens: u64,
}

/// `Proceed` target for a plan whose latest turn completed cleanly with steps remaining.
#[derive(PartialEq)]
pub(super) struct PlanProceed {
    pub chat_id: String,
    pub prompt: String,
}

#[derive(Default, PartialEq)]
pub(super) struct OverviewModel {
    pub goal: Option<OverviewGoalView>,
    pub git: OverviewGitModel,
    pub referenced_threads: Vec<(String, String, String)>,
    pub usage: Vec<ProviderUsage>,
    pub context_used: Option<ContextUsed>,
    pub plan_steps: Vec<PlanEntry>,
    pub plan_turn_ended: bool,
    pub plan_proceed: Option<PlanProceed>,
    pub subagents: Vec<OverviewSubagent>,
    pub bg_tasks: Vec<OverviewBgTask>,
    pub artifact_rows: Vec<OverviewArtifactRow>,
    pub artifact_count: usize,
    pub changed_count: usize,
    pub command_count: usize,
    pub total_add: u64,
    pub total_del: u64,
}

impl OverviewModel {
    pub(super) fn collect(snap: &WorkbenchState) -> Self {
        let mut model = Self {
            git: overview_git_model_for(snap),
            ..Self::default()
        };
        let Some(chat) = (snap.active_chat_id.as_deref()).and_then(|id| snap.chat_pages.get(id))
        else {
            model.collect_usage(snap);
            return model;
        };
        model.goal = extract_overview_goal(chat);
        model.referenced_threads = forked_from(snap, chat).into_iter().collect();
        model.subagents = collect_subagents(snap, chat);
        model.collect_plan(chat);
        let is_of_chat = snap.overview_terminals_chat_id == snap.active_chat_id;
        let terminals = is_of_chat.then_some(snap.overview_terminals.as_slice());
        model.bg_tasks = collect_bg_tasks(chat, terminals.unwrap_or_default());

        let files = snap.active_chat_edited_files(false);
        model.total_add = files.iter().filter_map(|f| f.additions).sum();
        model.total_del = files.iter().filter_map(|f| f.deletions).sum();
        model.changed_count = files.len();
        model.command_count = files.iter().filter(|f| f.by_command).count();

        let catalog = snap.active_chat_artifact_catalog_shared();
        let overview = snap.active_chat_artifact_overview();
        let has_db_catalog = snap.overview_artifacts.db.as_ref().is_some_and(|e| {
            e.host_id == snap.active_host_id()
                && snap
                    .active_project
                    .as_ref()
                    .is_some_and(|p| p.id == e.project_id)
                && snap.active_chat_id.as_deref() == Some(e.chat_id.as_str())
        });
        if !has_db_catalog && let Some(ov) = overview {
            model.artifact_count = ov.total_count.max(catalog.len());
            model.artifact_rows = ov
                .top_items
                .iter()
                .take(MAX_ARTIFACT_ROWS)
                .map(|summary| {
                    let art =
                        crate::agent::artifact_surface::summary_to_chat_artifact(summary, None);
                    OverviewArtifactRow {
                        icon: artifact_kind_icon(art.kind, &art.lang),
                        workspace_path: None,
                        badge: art.badge_label(),
                        unresolved: summary.unresolved_annotation_count,
                        artifact_id: summary.id.clone(),
                        title: summary.title.clone(),
                    }
                })
                .collect();
        } else {
            model.artifact_count = catalog.len().max(overview.map_or(0, |ov| ov.total_count));
            model.artifact_rows = catalog
                .iter()
                .take(MAX_ARTIFACT_ROWS)
                .map(|a| OverviewArtifactRow {
                    icon: artifact_kind_icon(a.kind, &a.lang),
                    workspace_path: match &a.origin {
                        ArtifactOrigin::WorkspaceFile { resource, .. } => {
                            Some(resource.relative_path.clone())
                        }
                        _ => None,
                    },
                    badge: a.badge_label(),
                    unresolved: a.summary_unresolved_annotations(),
                    artifact_id: a.id.clone(),
                    title: a.title.clone(),
                })
                .collect();
        }
        model.collect_usage(snap);
        model
    }

    fn collect_usage(&mut self, snap: &WorkbenchState) {
        let chat_key = &snap.active_chat_key();
        let brands = used_brands(snap, chat_key, &self.subagents);
        self.usage = QUOTA_RING_BRANDS
            .into_iter()
            .filter(|brand| brands.contains(brand))
            .map(|brand| provider_usage(brand, snap))
            .collect();
        let context = chat_context_usage(snap, chat_key);
        self.context_used = context
            .pct()
            .filter(|_| shows_context_usage() && context.used() > 0)
            .map(|pct| ContextUsed {
                pct: pct as u8,
                tokens: context.used(),
            });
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
        let is_latest_prompt = !(turns[..idx].iter())
            .flat_map(|newer| newer.items.as_slice())
            .any(is_user_prompt);
        let subagents_work = (self.subagents.iter()).any(|agent| agent.ui_state.is_active())
            || (chat.page.session_surface.iter())
                .flat_map(|surface| &surface.activities)
                .any(|activity| {
                    activity.kind.as_str() == "subagent"
                        && activity.state == SessionActivityState::Running
                });
        let still_working =
            subagents_work || is_latest_prompt && chat.view.cancellable_turn_id.is_some();
        self.plan_turn_ended = !still_working
            && (turn.terminal_at.is_some()
                || turn.state.is_terminal()
                || turn.terminal_reason.is_some());
        let vm = chat.view.turns.iter().find(|vm| vm.id == turn.id);
        let done = entries
            .iter()
            .filter(|e| e.state == PlanEntryState::Completed)
            .count();
        let show = should_show_plan_proceed(PlanProceedGate {
            is_latest_prompt,
            chat_running: subagents_work || chat.view.cancellable_turn_id.is_some(),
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

fn used_brands(
    snap: &WorkbenchState,
    chat_key: &str,
    subagents: &[OverviewSubagent],
) -> Vec<HarnessBrand> {
    let thread = snap.thread_of_chat(chat_key);
    let in_thread = |id: &str| {
        id == chat_key || thread.is_some_and(|thread| thread.chat_ids.iter().any(|chat| chat == id))
    };
    let chosen = snap.selection_for_chat(chat_key).harness_id;
    let chosen = (snap.harnesses.iter())
        .find(|harness| Some(&harness.id) == chosen.as_ref())
        .or_else(|| snap.selected_harness());
    let known = chat_brands(snap);
    let chats = (snap.all_chat_containers())
        .flat_map(|container| &container.rail_chats)
        .filter(|chat| in_thread(&chat.id))
        .filter_map(|chat| resolve_chat_brand(chat, &known, &snap.harnesses));
    let main_chat = thread
        .and_then(|thread| binding_brand(thread.thread.binding_id.as_deref()?, &snap.harnesses));
    let delegated = (thread.iter())
        .flat_map(|thread| &thread.chat_ids)
        .flat_map(|id| snap.delegated_subthreads_for(id))
        .map(|row| snap.resolve_sagerun_subagent_identity(row).mark);
    let marks = subagents.iter().map(|subagent| subagent.identity.mark);
    let helpers = marks.chain(delegated).filter_map(|mark| match mark {
        HarnessMark::Brand(brand) => Some(brand),
        HarnessMark::Monogram { .. } => None,
    });
    (chosen.and_then(|harness| harness.brand).into_iter())
        .chain(main_chat)
        .chain(chats)
        .chain(helpers)
        .collect()
}

fn forked_from(snap: &WorkbenchState, chat: &LoadedChat) -> Option<(String, String, String)> {
    let parent = chat.page.forked_from.as_ref()?.as_str();
    snap.all_chat_containers().find_map(|container| {
        let chat = container.rail_chats.iter().find(|chat| chat.id == parent)?;
        let title = match chat.title.trim() {
            "" => "Parent thread",
            _ => &chat.title,
        };
        Some((container.id.clone(), chat.id.clone(), title.to_owned()))
    })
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

    let turns = chat.page.turns.as_slice().iter();
    let is_new = |older: &TranscriptSubagent| {
        (older.child_thread_id.as_ref()).is_none_or(|child| !seen.contains(child))
    };
    let earlier = snap.earlier_subagents(parent_cid).filter(is_new);
    let items = turns.map(|turn| turn.items.as_slice());
    let mut natives = transcript_subagents(items, seen.clone());
    add_older_subagents(&mut natives, earlier);
    for native in natives {
        let identity = match native.origin {
            SubagentOrigin::SageRun => SubagentIdentity {
                harness_id: None,
                mark: HarnessMark::from_harness(None, &native.label, None),
                harness_display_name: "Sub-agent".to_owned(),
                model_id: None,
                model_display_name: None,
                effort: None,
                source: IdentitySource::Requested,
                origin: SubagentOrigin::SageRun,
            },
            SubagentOrigin::Native => snap.resolve_native_subagent_identity(
                Some(parent_cid),
                Some(&native.session_id),
                None,
                native.model.as_deref(),
                native.effort.as_deref(),
            ),
        };
        subagents.push(OverviewSubagent {
            item_id: native.item_id,
            child_thread_id: native.child_thread_id,
            role_label: native.label,
            identity,
            ui_state: native.state,
            state_reason: None,
            stalled: false,
            duration_tag: work_time(native.created_at, native.terminal_at, native.updated_at),
            is_shared_write: false,
        });
    }
    subagents
}

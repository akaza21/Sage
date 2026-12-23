//! Per-pane read-only subagent identity cache and `ToolPresentation::Subagent` row builder.

use std::collections::HashMap;

use gpui::{AnyElement, Entity};
use sage_acp_protocol::contract::SafeText;
use sage_acp_store::{ItemContent, ItemProjection, SubagentPresentationOrigin, ToolPresentation};
use sage_domain::harness::{HarnessBrand, ModelOption};
use sage_ui_model::{
    HarnessCatalogEntry, HarnessMark, IdentitySource, SageRunIdentityInput, SubagentIdentity,
    SubagentOrigin, SubagentUiState, resolve_native_identity, resolve_sagerun_identity,
    resolve_subagent_child_binding,
};

use super::super::format::{format_work_duration, turn_work_bounds};
use super::{SubagentRowProps, render_subagent_row};
use crate::state::WorkbenchState;
use crate::theme::SagePalette;

#[derive(Clone)]
struct CachedHarnessEntry {
    harness_id: String,
    binding_id: Option<String>,
    brand: Option<HarnessBrand>,
    display_name: String,
    models: Vec<ModelOption>,
}

/// Lightweight per-pane snapshot refreshed on projection/chat change so item/group renderers
/// resolve true child brand & model identity without borrowing `App`.
#[derive(Default, Clone)]
pub(in super::super) struct SubagentRenderCtx {
    cached_key: Option<(Option<String>, u64)>,
    session_bindings: HashMap<String, String>,
    delegated: Vec<sage_acp_service::SubthreadView>,
    harnesses: Vec<CachedHarnessEntry>,
}

impl SubagentRenderCtx {
    pub(in super::super) fn refresh(
        &mut self,
        state: &WorkbenchState,
        chat_id: Option<&str>,
        revision: u64,
    ) {
        let key = (chat_id.map(str::to_owned), revision);
        if self.cached_key.as_ref() == Some(&key) {
            return;
        }
        self.cached_key = Some(key);
        self.session_bindings.clear();
        if let Some(cid) = chat_id
            && let Some(loaded) = state.chat_pages.get(cid)
        {
            for sess in loaded.page.sessions.as_slice() {
                self.session_bindings.insert(
                    sess.id.as_str().to_owned(),
                    sess.binding_id.as_str().to_owned(),
                );
            }
        }
        self.delegated = chat_id
            .map(|cid| state.delegated_subthreads_for(cid).to_vec())
            .unwrap_or_default();
        self.harnesses = state
            .harnesses
            .iter()
            .map(|h| CachedHarnessEntry {
                harness_id: h.id.clone(),
                binding_id: h.binding_id.clone(),
                brand: h.brand,
                display_name: h.name.clone(),
                models: state.cached_models_for_harness(&h.id).to_vec(),
            })
            .collect();
    }

    fn catalog(&self) -> Vec<HarnessCatalogEntry<'_>> {
        self.harnesses
            .iter()
            .map(|h| HarnessCatalogEntry {
                harness_id: h.harness_id.as_str(),
                binding_id: h.binding_id.as_deref(),
                brand: h.brand,
                display_name: h.display_name.as_str(),
                models: h.models.as_slice(),
            })
            .collect()
    }

    pub(in super::super) fn find_delegated(
        &self,
        child_id: &str,
    ) -> Option<&sage_acp_service::SubthreadView> {
        self.delegated
            .iter()
            .find(|row| row.subthread_id == child_id)
    }

    /// Returns true when `item` is a Sage-run subagent spawn tool waiting for F1 user approval
    /// so collapsed work blocks never hide an interactive `Allow start` / `Decline` card (`F1V`).
    pub(in super::super) fn is_pending_spawn_approval_item(&self, item: &ItemProjection) -> bool {
        let ItemContent::ToolCall {
            presentation:
                ToolPresentation::Subagent {
                    activity_id: Some(aid),
                    origin: SubagentPresentationOrigin::SageRun,
                    label,
                    ..
                },
            ..
        } = &item.content
        else {
            return false;
        };
        if label.as_str().starts_with("Sent follow-up to") {
            return false;
        }
        self.find_delegated(aid.as_str()).is_some_and(|view| {
            SubagentUiState::from_sagerun(view.state.as_str(), view.wait_reason.map(|w| w.as_str()))
                == SubagentUiState::WaitingSpawnApproval
        })
    }

    pub(in super::super) fn resolve_native(
        &self,
        session_id: &str,
        fallback_binding: Option<&str>,
        model_id: Option<&str>,
        effort: Option<&str>,
    ) -> SubagentIdentity {
        let binding = self
            .session_bindings
            .get(session_id)
            .map(String::as_str)
            .or(fallback_binding);
        let catalog = self.catalog();
        resolve_native_identity(binding, model_id, effort, &catalog)
    }

    pub(in super::super) fn resolve_sagerun(
        &self,
        view: &sage_acp_service::SubthreadView,
    ) -> SubagentIdentity {
        let catalog = self.catalog();
        resolve_sagerun_identity(
            SageRunIdentityInput {
                harness_id: view.identity.harness_id.as_deref(),
                brand: view.identity.brand,
                model_id: view.identity.model_id.as_deref(),
                model_display_name: view.identity.model_display_name.as_deref(),
                effort: view.identity.effort.as_deref(),
                identity_source: view.identity.identity_source.as_str(),
            },
            &catalog,
        )
    }

    /// Resolves a `SageRun` tool item's identity without ever inheriting the parent's brand (`D2`):
    /// prefers the cached `SubthreadView`, then parses `harnessId`/`modelId`/`effort` from the
    /// spawn tool's `input_summary`, falling back to a neutral monogram.
    pub(in super::super) fn resolve_sagerun_item_identity(
        &self,
        child_id: Option<&str>,
        input_summary: Option<&str>,
        fallback_label: &str,
    ) -> SubagentIdentity {
        if let Some(view) = child_id.and_then(|cid| self.find_delegated(cid)) {
            return self.resolve_sagerun(view);
        }
        if let Some((hid, mid, eff)) = parse_spawn_input_identity(input_summary) {
            let catalog = self.catalog();
            return resolve_sagerun_identity(
                SageRunIdentityInput {
                    harness_id: hid.as_deref(),
                    brand: None,
                    model_id: mid.as_deref(),
                    model_display_name: None,
                    effort: eff.as_deref(),
                    identity_source: "requested",
                },
                &catalog,
            );
        }
        SubagentIdentity {
            harness_id: None,
            mark: HarnessMark::from_harness(None, fallback_label, None),
            harness_display_name: "Sub-agent".to_owned(),
            model_id: None,
            model_display_name: None,
            effort: None,
            source: IdentitySource::Requested,
            origin: SubagentOrigin::SageRun,
        }
    }
}

fn parse_spawn_input_identity(
    raw: Option<&str>,
) -> Option<(Option<String>, Option<String>, Option<String>)> {
    let text = raw?.trim();
    if !text.starts_with('{') {
        return None;
    }
    let val: serde_json::Value = serde_json::from_str(text).ok()?;
    let pick = |k: &str| {
        val.get(k)
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    let hid = pick("harnessId");
    let mid = pick("modelId");
    let eff = pick("effort");
    if hid.is_none() && mid.is_none() {
        return None;
    }
    Some((hid, mid, eff))
}

pub(in super::super) struct SubagentToolRowInput<'a> {
    pub slot_tag: &'a str,
    pub item: &'a ItemProjection,
    pub chat_id: Option<&'a str>,
    pub harness_id: Option<&'a str>,
    pub label: &'a str,
    pub activity_id: Option<&'a sage_acp_protocol::contract::SageActivityId>,
    pub origin: SubagentPresentationOrigin,
    pub summary: &'a str,
    pub turn_items: &'a [ItemProjection],
    pub subagent_ctx: &'a SubagentRenderCtx,
}

pub(in super::super) fn render_subagent_tool_item(
    input: &SubagentToolRowInput<'_>,
    state: &Entity<WorkbenchState>,
    palette: &SagePalette,
) -> AnyElement {
    let item = input.item;
    let item_id = item.id.as_str();
    let (created_at, ended_at) =
        turn_work_bounds(item.created_at, item.terminal_at, item.updated_at);
    let dur = format_work_duration(created_at, ended_at);

    if input.origin == SubagentPresentationOrigin::SageRun {
        let child_id = input.activity_id.map(|a| a.as_str());
        let (input_summary, output_summary) = match &item.content {
            ItemContent::ToolCall {
                input_summary,
                output_summary,
                ..
            } => (
                input_summary.as_ref().map(SafeText::as_str),
                output_summary.as_ref().map(SafeText::as_str),
            ),
            _ => (None, None),
        };
        let delegated = child_id.and_then(|cid| input.subagent_ctx.find_delegated(cid));
        let is_followup = input.label.starts_with("Sent follow-up to");
        let (role_label, identity, ui_state, state_reason, stalled, workspace_mode, access_mode) =
            if let Some(view) = delegated {
                let lbl = if is_followup {
                    format!("Sent follow-up to {}", view.title)
                } else {
                    view.title.clone()
                };
                (
                    lbl,
                    input.subagent_ctx.resolve_sagerun(view),
                    SubagentUiState::from_sagerun(
                        view.state.as_str(),
                        view.wait_reason.map(|w| w.as_str()),
                    ),
                    view.state_reason.as_deref(),
                    view.stalled,
                    Some(view.workspace_mode.as_str()),
                    Some(view.access_mode.as_str()),
                )
            } else {
                // D1/D2: never synthesize "Completed" from the spawn tool call before the child row loads.
                (
                    input.label.to_owned(),
                    input.subagent_ctx.resolve_sagerun_item_identity(
                        child_id,
                        input_summary,
                        input.label,
                    ),
                    SubagentUiState::from_spawn_call(item.tool_state),
                    output_summary.filter(|reason| !reason.starts_with('{')),
                    false,
                    None,
                    None,
                )
            };
        return render_subagent_row(
            &SubagentRowProps {
                id: format!("sub-tool-{}-{item_id}", input.slot_tag),
                parent_chat_id: input.chat_id,
                item_id,
                child_thread_id: child_id,
                role_label: &role_label,
                summary: "",
                identity,
                ui_state,
                state_reason,
                stalled,
                duration_tag: dur.as_deref(),
                is_followup,
                workspace_mode,
                access_mode,
            },
            state,
            palette,
        );
    }

    let bound =
        resolve_subagent_child_binding(input.turn_items, item, input.activity_id, input.label);
    let (target_item_id, child_thread_id) = bound.map_or((item_id, None), |(col_id, child_id)| {
        (col_id, Some(child_id))
    });
    let (rep_model, rep_effort, raw_state) = bound
        .and_then(|(col_id, child_id)| {
            input.turn_items.iter().find_map(|it| {
                if it.id.as_str() != col_id {
                    return None;
                }
                if let ItemContent::Collaboration {
                    model,
                    reasoning_effort,
                    agent_states,
                    ..
                } = &it.content
                {
                    let raw = agent_states
                        .as_slice()
                        .iter()
                        .find(|(k, _)| k.as_str() == child_id)
                        .or_else(|| agent_states.as_slice().first())
                        .map(|(_, st)| st.as_str());
                    Some((
                        model.as_ref().map(SafeText::as_str),
                        reasoning_effort.as_ref().map(SafeText::as_str),
                        raw,
                    ))
                } else {
                    None
                }
            })
        })
        .unwrap_or((None, None, None));
    let identity = input.subagent_ctx.resolve_native(
        item.session_id.as_str(),
        input.harness_id,
        rep_model,
        rep_effort,
    );
    let ui_state = SubagentUiState::from_native(raw_state, item.tool_state, Some(item.lifecycle));
    render_subagent_row(
        &SubagentRowProps {
            id: format!("sub-tool-{}-{item_id}", input.slot_tag),
            parent_chat_id: input.chat_id,
            item_id: target_item_id,
            child_thread_id,
            role_label: input.label,
            summary: input.summary,
            identity,
            ui_state,
            state_reason: None,
            stalled: false,
            duration_tag: dur.as_deref(),
            is_followup: false,
            workspace_mode: None,
            access_mode: None,
        },
        state,
        palette,
    )
}

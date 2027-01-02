//! Per-pane read-only subagent identity cache and `ToolPresentation::Subagent` row builder.

use std::borrow::Cow;
use std::collections::HashMap;

use gpui::AnyElement;
use sage_acp_protocol::contract::SageActivityId;
use sage_acp_store::{ItemContent, ItemProjection, SubagentPresentationOrigin, ToolPresentation};
use sage_domain::harness::{HarnessBrand, ModelOption};
use sage_ui_model::{
    HarnessCatalogEntry, HarnessMark, IdentitySource, SageRunIdentityInput, SubagentIdentity,
    SubagentOrigin, SubagentUiState, resolve_native_identity, resolve_sagerun_identity,
    resolve_subagent_child_binding,
};

use super::super::format::opt_str;
use super::super::format::work_time;
use super::super::tool_detail::ToolRow;
use super::{SubagentRowProps, is_follow_up, render_subagent_row};
use sage_gpui_core::state::WorkbenchState;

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
    pub(super) computer: String,
    pub(in super::super) is_narrow: bool,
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
        let host_id = state.active_host_id();
        self.computer = state.host_display_name(&host_id);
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
        if is_follow_up(label.as_str()) {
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

fn refusal_reason(output: &str) -> Option<Cow<'_, str>> {
    if !output.starts_with('{') {
        return Some(output.into());
    }
    let reply: serde_json::Value = serde_json::from_str(output).ok()?;
    let message = reply.pointer("/error/message")?.as_str()?;
    Some(message.to_owned().into())
}

pub(in super::super) fn render_subagent_tool_item(
    row: &ToolRow<'_>,
    label: &str,
    activity_id: Option<&SageActivityId>,
    origin: SubagentPresentationOrigin,
) -> AnyElement {
    let (ctx, item, known) = (row.ctx, row.item, &row.ctx.pane_ref.subagent_ctx);
    let item_id = item.id.as_str();
    let duration_tag = work_time(item.created_at, item.terminal_at, item.updated_at);

    if origin == SubagentPresentationOrigin::SageRun {
        let child_id = activity_id.map(|id| id.as_str());
        let ui_state = SubagentUiState::of_sage_run_call(child_id, item);
        let reason = row.output.and_then(refusal_reason);
        let refusal = (reason.as_deref()).filter(|_| ui_state == SubagentUiState::NotStarted);
        let identity = known.resolve_sagerun_item_identity(child_id, row.input, label);
        let props = SubagentRowProps {
            summary: refusal.unwrap_or_default(),
            state_reason: reason.as_deref(),
            duration_tag,
            is_followup: is_follow_up(label),
            ..SubagentRowProps::new(ctx, item_id, child_id, label, identity, ui_state)
        };
        return render_subagent_row(&props.with_delegated(known), ctx);
    }

    let bound = resolve_subagent_child_binding(ctx.turn.items.as_slice(), item, activity_id, label);
    let started_by = bound.and_then(|(started_by, child_id)| {
        let item =
            (ctx.turn.items.as_slice().iter()).find(|item| item.id.as_str() == started_by)?;
        match &item.content {
            ItemContent::Collaboration {
                model,
                reasoning_effort,
                agent_states,
                ..
            } => {
                let agents = agent_states.as_slice();
                let own = agents.iter().find(|(key, _)| key.as_str() == child_id);
                let state = own.or(agents.first()).map(|(_, state)| state.as_str());
                Some((opt_str(model), opt_str(reasoning_effort), state))
            }
            _ => None,
        }
    });
    let (model, effort, state) = started_by.unwrap_or_default();
    let session_id = item.session_id.as_str();
    let identity = known.resolve_native(session_id, ctx.harness_id, model, effort);
    let ui_state = SubagentUiState::from_native(state, item.tool_state, Some(item.lifecycle));
    let child_id = bound.map(|(_, child_id)| child_id);
    let props = SubagentRowProps {
        item_id: bound.map_or(item_id, |(started_by, _)| started_by),
        summary: row.output.or(row.input).unwrap_or_default(),
        duration_tag,
        ..SubagentRowProps::new(ctx, item_id, child_id, label, identity, ui_state)
    };
    render_subagent_row(&props, ctx)
}

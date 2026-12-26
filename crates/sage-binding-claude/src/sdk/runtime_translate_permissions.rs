use serde::Serialize;
use sha2::{Digest, Sha256};

use sage_acp_protocol::{
    contract::{BoundedVec, SafeText},
    intent::{
        ALWAYS_ALLOW_SCOPES_MAX, ExternalId, NormalizedPayload, PermissionOptionKind, ToolCategory,
    },
    lifecycle::{ItemLifecycle, ServerRequestState, ToolState},
};

use super::super::{bridge::PermissionAsk, tools::ToolSpec, tools_result::spec_detail};
pub(in crate::sdk) use super::permission_text::{DenialRecord, DenialState, PermissionReply};
use super::permission_text::{
    always_allow_scopes_of, build_reason, build_summary, displayable_command,
};
use super::{SdkTranslator, TrackedTool, Turn, turn_scoped_key};
use crate::option_admitted;
use sage_acp_core::{
    AdapterEvent, AdapterRuntimeError, OrAdapterError, ToolInsertOutcome,
    collapse_windows_path_backslashes, normalized_label_text,
};

#[derive(Serialize)]
struct DigestEnvelope<'a> {
    tool_name: &'a str,
    tool_call_id: &'a str,
    input: &'a serde_json::Value,
    title: &'a Option<String>,
    blocked_path: &'a Option<String>,
    decision_reason: &'a Option<String>,
}

impl SdkTranslator {
    pub(super) fn translate_permission_ask(
        &mut self,
        ask: PermissionAsk,
        turn: &mut Turn<'_>,
    ) -> Result<(), AdapterRuntimeError> {
        let external_req_id = ExternalId::new("permissionRequest", &ask.wire_id).or_frame()?;
        let digest = Sha256::digest(
            serde_json::to_vec(&DigestEnvelope {
                tool_name: &ask.tool_name,
                tool_call_id: &ask.tool_call_id,
                input: &ask.input,
                title: &ask.title,
                blocked_path: &ask.blocked_path,
                decision_reason: &ask.decision_reason,
            })
            .or_frame()?,
        )
        .into();
        let known = self.tools.get(&ask.tool_call_id);
        if known.is_some_and(|tool| tool.state.is_terminal()) {
            turn.out.push(AdapterEvent::IgnoredLate);
            return Ok(());
        }
        let spec = ToolSpec::from_call(&ask.tool_name, &ask.input);
        if !self.show_asking_tool(&ask, &spec, turn)? {
            return Ok(());
        }
        let tool = self.tools.get(&ask.tool_call_id).or_frame()?;
        let category = tool.category;
        let input = tool.input_summary.as_ref();
        let label = tool.label.as_str();
        let summary = build_summary(label, category, &spec, input, turn.resources)?;
        let reason = build_reason(&ask, &spec, label, summary.as_str(), turn.resources);

        let mut always = ask.always;
        always.retain(|choice| {
            !choice.id.is_empty()
                && choice.id.len() <= 64
                && option_admitted(
                    &choice.id,
                    "allow_always",
                    category == ToolCategory::SwitchMode,
                )
        });
        always.truncate(ALWAYS_ALLOW_SCOPES_MAX);
        let kinds = [
            (ask.user_input.is_none(), PermissionOptionKind::AllowOnce),
            (!always.is_empty(), PermissionOptionKind::AllowAlways),
            (true, PermissionOptionKind::RejectOnce),
        ];
        let kinds = kinds.into_iter().filter(|(offered, _)| *offered);
        let kinds = kinds.map(|(_, kind)| kind).collect();
        turn.out.push(AdapterEvent::PermissionRequest {
            turn_id: turn.turn_id()?,
            item_id: turn.item_id(&external_req_id)?,
            external_request_id: external_req_id,
            payload: NormalizedPayload::PermissionRequest {
                category,
                summary,
                offered_option_kinds: Some(
                    BoundedVec::new("permissionOptionKinds", kinds).or_frame()?,
                ),
                always_allow_scopes: always_allow_scopes_of(&always),
                accepts_deny_reason: true,
                reason,
                user_input: ask.user_input.map(Box::new),
                is_plan_approval: ask.tool_name.eq_ignore_ascii_case("ExitPlanMode"),
            },
            request_payload_digest: digest,
        });
        let always = always.into_iter().map(|choice| choice.id).collect();
        self.reserve_denial(ask.wire_id, ask.tool_call_id, ask.once, always);
        Ok(())
    }

    fn show_asking_tool(
        &mut self,
        ask: &PermissionAsk,
        spec: &ToolSpec,
        turn: &mut Turn<'_>,
    ) -> Result<bool, AdapterRuntimeError> {
        let command_cwd = [
            "cwd",
            "Cwd",
            "WorkingDirectory",
            "workingDirectory",
            "working_directory",
            "workdir",
        ]
        .iter()
        .find_map(|key| ask.input.get(*key))
        .and_then(serde_json::Value::as_str)
        .filter(|dir| !dir.trim().is_empty());
        let command = spec
            .command
            .as_deref()
            .filter(|command| !command.trim().is_empty())
            .map(|command| displayable_command(command, command_cwd, turn.resources));
        let requested_label = |generic: bool| {
            let named = ask.display_name.as_deref();
            let named = named.filter(|name| generic && !name.eq_ignore_ascii_case("redacted"));
            let asked = ask.title.as_deref().or(named);
            asked
                .filter(|text| !text.trim().is_empty())
                .and_then(|text| {
                    let clean = collapse_windows_path_backslashes(text);
                    normalized_label_text("toolLabel", clean.as_ref()).ok()
                })
        };
        let id = &ask.tool_call_id;
        let changed = if let Some(tool) = self.tools.get_mut(id) {
            let mut changed = tool.state != ToolState::WaitingForApproval;
            tool.state = ToolState::WaitingForApproval;
            if let Some(label) = requested_label(tool.generic_label)
                && (tool.generic_label || ask.title.is_some())
                && label != tool.label
            {
                tool.label = label;
                tool.generic_label = false;
                changed = true;
            }
            if command.is_some() && command != tool.input_summary {
                tool.input_summary = command;
                changed = true;
            }
            if spec.plan_text.is_some() {
                let asked = spec_detail(spec).map(Box::new);
                changed |= tool.execution.detail != asked;
                tool.execution.detail = asked;
            }
            changed
        } else {
            let row = turn_scoped_key(id, None)?;
            let mut tool = TrackedTool::new(row, spec, turn.resources)?;
            tool.state = ToolState::WaitingForApproval;
            let label = requested_label(spec.generic_label).or_else(|| {
                let clean = collapse_windows_path_backslashes(&spec.label);
                normalized_label_text("toolLabel", clean.as_ref()).ok()
            });
            tool.label = label.unwrap_or(tool.label);
            tool.generic_label = spec.generic_label && ask.title.is_none();
            tool.input_summary = command;
            let kept = self.tools.insert(id.clone(), tool);
            if matches!(kept, ToolInsertOutcome::ActiveCapReached) {
                return Ok(false);
            }
            self.tools.set_pinned(id, true);
            true
        };
        if changed {
            self.push_tool_event(id, ItemLifecycle::Streaming, turn)?;
        }
        Ok(true)
    }

    pub(in crate::sdk) fn settle_tool_permission(
        &mut self,
        tool_id: &str,
        state: ToolState,
        summary_msg: &str,
        turn: &mut Turn<'_>,
    ) -> Result<(), AdapterRuntimeError> {
        let Some(tool) = self.tools.get_mut(tool_id) else {
            return Ok(());
        };
        if tool.state.is_terminal() {
            turn.out.push(AdapterEvent::IgnoredDuplicate);
            return Ok(());
        }
        tool.state = state;
        tool.output_summary = Some(SafeText::new("toolOutput", summary_msg).or_frame()?);
        self.push_tool_event(tool_id, ItemLifecycle::Completed, turn)?;
        self.diffs
            .settle_tool_diffs(tool_id, false, false, None, turn)?;
        Ok(())
    }

    pub(super) fn tool_running_update(
        &mut self,
        tool_id: &str,
        turn: &mut Turn<'_>,
    ) -> Result<(), AdapterRuntimeError> {
        let tool = self.tools.get_mut(tool_id);
        if let Some(tool) = tool.filter(|tool| !tool.state.is_terminal()) {
            tool.state = ToolState::InProgress;
            self.push_tool_event(tool_id, ItemLifecycle::Streaming, turn)?;
        }
        Ok(())
    }

    pub(super) fn push_tool_event(
        &self,
        tool_id: &str,
        lifecycle: ItemLifecycle,
        turn: &mut Turn<'_>,
    ) -> Result<(), AdapterRuntimeError> {
        let tool = self.tools.get(tool_id).or_frame()?;
        turn.item(&tool.row, lifecycle, Some(tool.state), tool.payload())
    }

    pub(super) fn resolve_withdrawn(
        &mut self,
        wire_id: &str,
        tool_goes_on: bool,
        turn: &mut Turn<'_>,
    ) -> Result<(), AdapterRuntimeError> {
        let Some(record) = self
            .denials
            .get_mut(wire_id)
            .filter(|record| record.state == DenialState::Pending)
        else {
            return Ok(());
        };
        record.reply = PermissionReply::Cancelled;
        record.state = DenialState::Written;
        let tool_id = record.tool_id.clone();
        if tool_goes_on {
            self.tool_running_update(&tool_id, turn)?;
        } else {
            let state = ToolState::Cancelled;
            self.settle_tool_permission(&tool_id, state, "Permission cancelled", turn)?;
        }
        turn.out.push(AdapterEvent::PermissionResolved {
            turn_id: turn.turn_id()?,
            external_request_id: ExternalId::new("permissionRequest", wire_id).or_frame()?,
            state: ServerRequestState::Cancelled,
        });
        Ok(())
    }
}

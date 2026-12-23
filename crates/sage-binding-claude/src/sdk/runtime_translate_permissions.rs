use std::collections::BTreeMap;

use serde::Serialize;
use sha2::{Digest, Sha256};

use sage_acp_protocol::{
    contract::{BoundedVec, SafeText},
    intent::{
        ALWAYS_ALLOW_SCOPES_MAX, AlwaysAllowScopes, ExternalId, NormalizedPayload,
        PermissionOptionKind, ToolCategory,
    },
    lifecycle::{ItemLifecycle, ServerRequestState, ToolState},
};

use super::super::{
    bridge::{PermissionAsk, PermissionChoice, Withdrawal},
    tools::ToolSpec,
};
pub(in crate::sdk) use super::permission_text::{DenialRecord, DenialState, PermissionReply};
use super::permission_text::{
    always_allow_scopes_of, build_reason, build_summary, displayable_command, reserve_denial,
};
use super::{SdkTranslator, TrackedTool, TurnIds, map_locations, turn_scoped_key};
use crate::option_admitted;
use sage_acp_core::{AdapterEvent, AdapterRuntimeError, ResourceMapper};
use sage_acp_core::{collapse_windows_path_backslashes, normalized_label_text};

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
    pub(in crate::sdk) fn translate_permission_ask(
        &mut self,
        ask: PermissionAsk,
        identity: &TurnIds<'_>,
        denials: &mut BTreeMap<String, DenialRecord>,
        next_denial_sequence: &mut u64,
        resources: &dyn ResourceMapper,
        out: &mut Vec<AdapterEvent>,
    ) -> Result<(), AdapterRuntimeError> {
        let external_req_id = ExternalId::new("permissionRequest", &ask.wire_id)
            .map_err(|_| AdapterRuntimeError::Frame)?;
        let digest = Sha256::digest(
            serde_json::to_vec(&DigestEnvelope {
                tool_name: &ask.tool_name,
                tool_call_id: &ask.tool_call_id,
                input: &ask.input,
                title: &ask.title,
                blocked_path: &ask.blocked_path,
                decision_reason: &ask.decision_reason,
            })
            .map_err(|_| AdapterRuntimeError::Frame)?,
        )
        .into();

        if let Some(current) = self.tools.get(&ask.tool_call_id).map(|t| t.state)
            && current.is_terminal()
        {
            out.push(AdapterEvent::IgnoredLate);
            return Ok(());
        }

        let roots = resources.lexical_roots();
        let spec = ToolSpec::from_call(&ask.tool_name, &ask.input);
        let command_cwd = ask
            .input
            .get("cwd")
            .or_else(|| ask.input.get("Cwd"))
            .or_else(|| ask.input.get("WorkingDirectory"))
            .or_else(|| ask.input.get("workingDirectory"))
            .or_else(|| ask.input.get("working_directory"))
            .or_else(|| ask.input.get("workdir"))
            .and_then(serde_json::Value::as_str)
            .filter(|dir| !dir.trim().is_empty());
        let command_input = spec
            .command
            .as_deref()
            .filter(|cmd| !cmd.trim().is_empty())
            .map(|cmd| displayable_command(cmd, command_cwd, resources));
        let requested_label = |generic: bool| {
            ask.elicitation_title
                .as_deref()
                .or(ask.title.as_deref())
                .or_else(|| {
                    ask.display_name
                        .as_deref()
                        .filter(|d| !d.eq_ignore_ascii_case("redacted") && generic)
                })
                .filter(|t| !t.trim().is_empty())
                .and_then(|t| {
                    let clean = collapse_windows_path_backslashes(t);
                    normalized_label_text::<512>("toolLabel", clean.as_ref()).ok()
                })
        };

        let (emit_row, category, current_label) = if let Some(tracked) =
            self.tools.get_mut(&ask.tool_call_id)
        {
            let prev_state = tracked.state;
            tracked.state = ToolState::WaitingForApproval;
            let mut changed = prev_state != ToolState::WaitingForApproval;
            if let Some(new_label) = requested_label(tracked.generic_label)
                && (tracked.generic_label || ask.title.is_some() || ask.elicitation_title.is_some())
                && new_label != tracked.label
            {
                tracked.label = new_label;
                tracked.generic_label = false;
                changed = true;
            }
            if let Some(cmd) = command_input
                && tracked.input_summary.as_ref() != Some(&cmd)
            {
                tracked.input_summary = Some(cmd);
                changed = true;
            }
            (changed, tracked.category, tracked.label.clone())
        } else {
            let generic = spec.generic_label;
            let label = requested_label(generic).unwrap_or_else(|| {
                let clean = collapse_windows_path_backslashes(&spec.label);
                normalized_label_text::<512>("toolLabel", clean.as_ref()).expect("spec label")
            });
            let locations = map_locations(&spec.paths, resources)?;
            let tracked = TrackedTool {
                row: turn_scoped_key(&ask.tool_call_id, None)?,
                state: ToolState::WaitingForApproval,
                category: spec.category,
                label: label.clone(),
                generic_label: generic && ask.title.is_none() && ask.elicitation_title.is_none(),
                input_summary: command_input.or_else(|| {
                    spec.command.as_deref().and_then(|c| {
                        sage_acp_core::sanitize_permission_command_with_cwd(c, command_cwd, &roots)
                            .ok()
                    })
                }),
                output_summary: None,
                locations,
                execution: super::super::tools_result::spec_execution(&spec),
            };
            if matches!(
                self.tools.insert(ask.tool_call_id.clone(), tracked),
                sage_acp_core::ToolInsertOutcome::ActiveCapReached
            ) {
                return Ok(());
            }
            self.tools.set_pinned(&ask.tool_call_id, true);
            (true, spec.category, label)
        };

        if emit_row {
            self.push_tool_event(&ask.tool_call_id, ItemLifecycle::Streaming, identity, out)?;
        }

        let summary = build_summary(
            current_label.as_str(),
            category,
            &spec,
            self.tools
                .get(&ask.tool_call_id)
                .and_then(|t| t.input_summary.as_ref()),
        )?;
        let reason = build_reason(
            &ask,
            &spec,
            current_label.as_str(),
            summary.as_str(),
            resources,
        );

        let allow_once_option_id = ask
            .options
            .iter()
            .find(|opt| opt.kind == PermissionOptionKind::AllowOnce)
            .map(|opt| opt.id.clone());
        let always: Vec<&PermissionChoice> = ask
            .options
            .iter()
            .filter(|opt| {
                opt.kind == PermissionOptionKind::AllowAlways
                    && !opt.id.is_empty()
                    && opt.id.len() <= 64
                    && option_admitted(
                        &opt.id,
                        "allow_always",
                        category == ToolCategory::SwitchMode,
                    )
            })
            .take(ALWAYS_ALLOW_SCOPES_MAX)
            .collect();
        let always_ids: Vec<String> = always.iter().map(|opt| opt.id.clone()).collect();
        let (offered_option_kinds, always_allow_scopes, accepts_deny_reason) =
            if ask.user_input.is_some() {
                (
                    Some(
                        BoundedVec::new(
                            "permissionOptionKinds",
                            vec![PermissionOptionKind::RejectOnce],
                        )
                        .map_err(|_| AdapterRuntimeError::Frame)?,
                    ),
                    AlwaysAllowScopes::default(),
                    true,
                )
            } else {
                let mut kinds = Vec::new();
                if allow_once_option_id.is_some() {
                    kinds.push(PermissionOptionKind::AllowOnce);
                }
                if !always.is_empty() {
                    kinds.push(PermissionOptionKind::AllowAlways);
                }
                kinds.push(PermissionOptionKind::RejectOnce);
                (
                    Some(
                        BoundedVec::new("permissionOptionKinds", kinds)
                            .map_err(|_| AdapterRuntimeError::Frame)?,
                    ),
                    always_allow_scopes_of(&always),
                    true,
                )
            };

        out.push(AdapterEvent::PermissionRequest {
            turn_id: identity.turn_id()?,
            item_id: identity.item_id(&external_req_id)?,
            external_request_id: external_req_id,
            payload: NormalizedPayload::PermissionRequest {
                category,
                summary,
                offered_option_kinds,
                always_allow_scopes,
                accepts_deny_reason,
                reason,
                user_input: ask.user_input.map(Box::new),
                is_plan_approval: ask.tool_name.eq_ignore_ascii_case("ExitPlanMode"),
            },
            request_payload_digest: digest,
        });

        reserve_denial(
            denials,
            next_denial_sequence,
            &ask.wire_id,
            ask.tool_call_id,
            allow_once_option_id,
            always_ids,
        );
        Ok(())
    }

    pub(in crate::sdk) fn settle_tool_permission(
        &mut self,
        tool_id: &str,
        state: ToolState,
        summary_msg: &str,
        identity: &TurnIds<'_>,
        resources: &dyn ResourceMapper,
    ) -> Result<Vec<AdapterEvent>, AdapterRuntimeError> {
        let Some(tool) = self.tools.get_mut(tool_id) else {
            return Ok(Vec::new());
        };
        if tool.state.is_terminal() {
            return Ok(vec![AdapterEvent::IgnoredDuplicate]);
        }
        tool.state = state;
        tool.output_summary =
            Some(SafeText::new("toolOutput", summary_msg).map_err(|_| AdapterRuntimeError::Frame)?);
        let mut events = Vec::new();
        self.push_tool_event(tool_id, ItemLifecycle::Completed, identity, &mut events)?;
        self.diffs.settle_tool_diffs(
            super::diffs::SettleDiffParams {
                tool_id,
                succeeded: false,
                is_create: false,
                original_file: None,
            },
            resources,
            &|k| identity.item_id(k),
            &mut events,
        )?;
        Ok(events)
    }

    pub(in crate::sdk) fn tool_running_update(
        &mut self,
        tool_id: &str,
        identity: &TurnIds<'_>,
        out: &mut Vec<AdapterEvent>,
    ) -> Result<(), AdapterRuntimeError> {
        let Some(tool) = self.tools.get_mut(tool_id) else {
            return Ok(());
        };
        if !tool.state.is_terminal() {
            tool.state = ToolState::InProgress;
            self.push_tool_event(tool_id, ItemLifecycle::Streaming, identity, out)?;
        }
        Ok(())
    }

    pub(in crate::sdk) fn push_tool_event(
        &self,
        tool_id: &str,
        lifecycle: ItemLifecycle,
        identity: &TurnIds<'_>,
        out: &mut Vec<AdapterEvent>,
    ) -> Result<(), AdapterRuntimeError> {
        let tool = self.tools.get(tool_id).ok_or(AdapterRuntimeError::Frame)?;
        out.push(AdapterEvent::Item {
            id: identity.item_id(&tool.row)?,
            lifecycle,
            tool_state: Some(tool.state),
            payload: NormalizedPayload::ToolCall {
                category: tool.category,
                label: tool.label.clone(),
                input_summary: tool.input_summary.clone(),
                output_summary: tool.output_summary.clone(),
                locations: tool.locations.clone(),
                command_activity: Default::default(),
                execution: tool.execution.clone(),
            },
        });
        Ok(())
    }

    pub(in crate::sdk) fn resolve_withdrawn(
        &mut self,
        withdrawal: &Withdrawal,
        identity: &TurnIds<'_>,
        denials: &mut BTreeMap<String, DenialRecord>,
        resources: &dyn ResourceMapper,
        out: &mut Vec<AdapterEvent>,
    ) -> Result<(), AdapterRuntimeError> {
        let Some(record) = denials
            .get_mut(&withdrawal.wire_id)
            .filter(|record| record.state == DenialState::Pending)
        else {
            return Ok(());
        };
        record.reply = PermissionReply::Cancelled;
        record.state = DenialState::Written;
        let tool_id = record.tool_id.clone();
        if withdrawal.tool_goes_on {
            self.tool_running_update(&tool_id, identity, out)?;
        } else {
            out.extend(self.settle_tool_permission(
                &tool_id,
                ToolState::Cancelled,
                "Permission cancelled",
                identity,
                resources,
            )?);
        }
        let request_id = ExternalId::new("permissionRequest", &withdrawal.wire_id)
            .map_err(|_| AdapterRuntimeError::Frame)?;
        out.push(AdapterEvent::PermissionResolved {
            turn_id: identity.turn_id()?,
            external_request_id: request_id,
            state: ServerRequestState::Cancelled,
        });
        Ok(())
    }
}

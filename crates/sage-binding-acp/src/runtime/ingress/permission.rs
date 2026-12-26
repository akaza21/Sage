use serde_json::{Value, json};

use sage_acp_core::{
    AdapterBatch, AdapterEvent as SharedEvent, AdapterRuntimeError, EgressToken, HarnessReplyKind,
    MessageFields, OrAdapterError,
};
use sage_acp_protocol::{
    access_mode::SessionAccessMode, contract::SafeText, intent::NormalizedPayload,
};

use super::super::super::translator::{AdapterEvent as StandardEvent, TranslationError};
use super::super::{
    PermissionIntent, PermissionReply, PermissionState, StandardAcpRuntime, answer,
    permission_identity, scoped_permission_id, telling,
};
use super::builtin_mcp::{BuiltinSageMcpKind, classify_builtin_sage_mcp_permission};
use super::created_file::{asks_for_new_file, created_file_content};
use super::path::{is_read_only_inspection_permission, workspace_edit_path, workspace_roots};
use super::permission_egress::{offered_option_id, permission_egress};

impl StandardAcpRuntime {
    pub(super) fn ingest_permission_request(
        &mut self,
        value: Value,
        request_digest: [u8; 32],
        compacted: bool,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        if value.text("method") != Some("session/request_permission") {
            return Err(AdapterRuntimeError::MandatoryDenyTeardown);
        }
        let (wire_request_id, translator_id, wire_id) = permission_identity(value.get("id"))?;
        let request_id =
            scoped_permission_id(&self.session_id, self.runtime_epoch, &wire_request_id)?;
        let tool_id = value
            .pointer("/params/toolCall/toolCallId")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty() && id.len() <= 512)
            .or_teardown()?
            .to_owned();
        if let Some(existing) = self.permissions.get(request_id.as_str()) {
            if existing.request_digest != request_digest {
                return Err(AdapterRuntimeError::MandatoryDenyTeardown);
            }
            if existing.state != PermissionState::Written {
                return telling(SharedEvent::IgnoredDuplicate);
            }
            let egress = permission_egress(
                &request_id,
                &existing.wire_id,
                existing.reply,
                true,
                existing.option_id(existing.reply),
            )?;
            return AdapterBatch::new(vec![SharedEvent::IgnoredDuplicate], vec![egress]);
        }
        let allow_once_option_id = offered_option_id(&value, "allow_once");
        let allow_always_option_id = offered_option_id(&value, "allow_always");
        let active = self.active.as_ref().or_teardown()?;
        let turn = active.turn.as_ref().or_teardown()?;
        let (access_mode, turn_request_id) = (turn.access_mode, turn.request_id);
        let approved_path = workspace_edit_path(&value, &self.workspace_root);
        let created_file_content = created_file_content(&value, approved_path.as_deref());
        if self.permissions.len()
            >= sage_core::limits::LIMITS.queues.server_requests_per_session as usize
        {
            let written = || {
                self.permissions
                    .iter()
                    .filter(|(_, record)| record.state == PermissionState::Written)
            };
            let retired = written()
                .find(|(_, record)| active.translator.is_tool_terminal(&record.tool_id))
                .or_else(|| written().next())
                .map(|(key, _)| key.clone());
            let Some(key) = retired else {
                return cancel_permission(&wire_id, Vec::new());
            };
            self.permissions.remove(&key);
        }
        // Never auto-allow a compacted dense permission request (`_meta` and
        // other non-protected fields may have been stripped during compaction).
        let can_allow = !compacted && allow_once_option_id.is_some();
        let builtin_mcp = can_allow
            .then(|| {
                classify_builtin_sage_mcp_permission(
                    self.has_artifacts_mcp,
                    &active.translator,
                    &tool_id,
                    &value,
                )
            })
            .flatten();
        let reply = self.first_reply(
            access_mode,
            can_allow,
            &value,
            builtin_mcp,
            approved_path.is_some(),
        );
        if reply == PermissionReply::Deny && self.translate_permission(&value)?.is_none() {
            return cancel_permission(&wire_id, Vec::new());
        }
        let coalesced = self.active.as_mut().or_teardown()?.coalescer.drain();
        let mut published = self.translate_events(coalesced)?;
        if reply != PermissionReply::Deny {
            let Some(translated) = self.translate_permission(&value)? else {
                return cancel_permission(&wire_id, published);
            };
            let mut saw_permission = false;
            for event in translated {
                let StandardEvent::Item {
                    external_key,
                    lifecycle,
                    tool_state,
                    mut payload,
                } = event
                else {
                    return Err(AdapterRuntimeError::MandatoryDenyTeardown);
                };
                let NormalizedPayload::PermissionRequest { summary, .. } = &mut payload else {
                    published.push(SharedEvent::Item {
                        id: self.item_identity(external_key)?,
                        lifecycle,
                        tool_state,
                        payload,
                    });
                    continue;
                };
                saw_permission = true;
                if let Some(edit) = summary.as_str().strip_prefix("Edit ")
                    && asks_for_new_file(&value, &self.workspace_root)
                    && let Ok(create) = SafeText::new("permissionSummary", format!("Create {edit}"))
                {
                    *summary = create;
                }
                if reply == PermissionReply::AwaitUser {
                    published.push(SharedEvent::PermissionRequest {
                        turn_id: self.turn_identity()?,
                        item_id: self.item_identity(request_id.clone())?,
                        external_request_id: request_id.clone(),
                        payload,
                        request_payload_digest: request_digest,
                    });
                }
            }
            if !saw_permission {
                return Err(AdapterRuntimeError::MandatoryDenyTeardown);
            }
        }
        let egress = if reply == PermissionReply::AwaitUser {
            Vec::new()
        } else {
            vec![permission_egress(
                &request_id,
                &wire_id,
                reply,
                false,
                allow_once_option_id.as_deref(),
            )?]
        };
        self.permissions.insert(
            request_id.as_str().to_owned(),
            PermissionIntent {
                translator_id,
                tool_id,
                request_digest,
                wire_id,
                allow_once_option_id,
                allow_always_option_id,
                reply,
                state: PermissionState::Pending,
                turn_request_id,
                approved_path,
                client_write_used: false,
                created_file_content,
                created_file_written: false,
            },
        );
        self.held.split_batch(published, egress)
    }

    fn first_reply(
        &self,
        access_mode: SessionAccessMode,
        can_allow: bool,
        request: &Value,
        builtin_mcp: Option<BuiltinSageMcpKind>,
        edits_workspace: bool,
    ) -> PermissionReply {
        let inspects = || can_allow && is_read_only_inspection_permission(request);
        let browser_or_agents = builtin_mcp == Some(BuiltinSageMcpKind::BrowserOrAgents);
        let allowed = match (self.profile.mode_governed_access, access_mode) {
            (true, SessionAccessMode::FullAccess) if self.full_access => can_allow,
            (true, SessionAccessMode::Auto | SessionAccessMode::AcceptEdits) => {
                builtin_mcp.is_some()
            }
            (true, SessionAccessMode::Plan) => browser_or_agents || inspects(),
            (_, SessionAccessMode::Ask) => browser_or_agents,
            (false, SessionAccessMode::WorkspaceWrite) => {
                builtin_mcp.is_some() || (can_allow && edits_workspace)
            }
            (false, SessionAccessMode::ReadOnly) if inspects() => true,
            _ => return PermissionReply::Deny,
        };
        if allowed {
            PermissionReply::AllowOnce
        } else {
            PermissionReply::AwaitUser
        }
    }

    fn translate_permission(
        &mut self,
        request: &Value,
    ) -> Result<Option<Vec<StandardEvent>>, AdapterRuntimeError> {
        let roots = workspace_roots(&self.workspace_root, &self.additional_roots);
        let translator = &mut self.active.as_mut().or_teardown()?.translator;
        match translator.translate_permission_request_value_with_roots(request.clone(), &roots) {
            Ok(events) => Ok(Some(events)),
            Err(TranslationError::PermissionLimit) => Ok(None),
            Err(_) => Err(AdapterRuntimeError::MandatoryDenyTeardown),
        }
    }
}

fn cancel_permission(
    wire_id: &Value,
    published: Vec<SharedEvent>,
) -> Result<AdapterBatch, AdapterRuntimeError> {
    let egress = answer(
        wire_id,
        Ok(json!({"outcome": {"outcome": "cancelled"}})),
        EgressToken::harness_reply(HarnessReplyKind::Rejected),
    )?;
    AdapterBatch::new(published, vec![egress])
}

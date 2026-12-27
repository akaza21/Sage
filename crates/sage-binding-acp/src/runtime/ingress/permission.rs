use serde_json::{Value, json};

use sage_acp_core::{
    AdapterBatch, AdapterEvent as SharedEvent, AdapterRuntimeError, MessageFields, OrAdapterError,
};
use sage_acp_protocol::{
    access_mode::SessionAccessMode, contract::SafeText, intent::NormalizedPayload,
};

use super::super::super::translator::AdapterEvent as StandardEvent;
use super::super::{
    PermissionIntent, PermissionReply, PermissionState, StandardAcpRuntime, outbound,
    permission_identity,
};
use super::created_file::{asks_for_new_file, created_file_content};
use super::path::{
    is_read_only_inspection_permission, workspace_edit_path, workspace_edit_target, workspace_roots,
};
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
        let request_id = super::super::scoped_permission_id(
            &self.session_id,
            self.runtime_epoch,
            &wire_request_id,
        )?;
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
            if existing.state == PermissionState::Written {
                let egress = permission_egress(
                    &request_id,
                    &existing.wire_id,
                    existing.reply,
                    true,
                    match existing.reply {
                        PermissionReply::AllowAlways => existing.allow_always_option_id.as_deref(),
                        PermissionReply::Deny => existing.reject_once_option_id.as_deref(),
                        _ => existing.allow_once_option_id.as_deref(),
                    },
                )?;
                return AdapterBatch::new(vec![SharedEvent::IgnoredDuplicate], vec![egress]);
            }
            return AdapterBatch::new(vec![SharedEvent::IgnoredDuplicate], Vec::new());
        }
        let allow_once_option_id = offered_option_id(&value, "allow_once");
        let allow_always_option_id = offered_option_id(&value, "allow_always");
        let reject_once_option_id = offered_option_id(&value, "reject_once");
        let active = self.active.as_mut().or_teardown()?;
        let access_mode = active.turn.as_ref().or_teardown()?.access_mode;
        let turn_request_id = active.turn.as_ref().expect("active turn").request_id;
        let approved_path = workspace_edit_path(&value, &self.workspace_root);
        let created_file_content = created_file_content(&value, approved_path.as_deref());
        if self.permissions.len()
            >= sage_core::limits::LIMITS.queues.server_requests_per_session as usize
        {
            let retired = self
                .permissions
                .iter()
                .find(|(_, record)| {
                    record.state == PermissionState::Written
                        && active.translator.is_tool_terminal(&record.tool_id)
                })
                .or_else(|| {
                    self.permissions
                        .iter()
                        .find(|(_, record)| record.state == PermissionState::Written)
                })
                .map(|(key, _)| key.clone());
            match retired {
                Some(key) => {
                    self.permissions.remove(&key);
                }
                None => return auto_cancel_permission(&wire_id, Vec::new()),
            }
        }
        // Never auto-allow a compacted dense permission request (`_meta` and
        // other non-protected fields may have been stripped during compaction).
        let builtin_mcp = (!compacted && allow_once_option_id.is_some())
            .then(|| {
                super::builtin_mcp::classify_builtin_sage_mcp_permission(
                    self.has_artifacts_mcp,
                    &active.translator,
                    &tool_id,
                    &value,
                )
            })
            .flatten();
        let reply = if self.profile.mode_governed_access {
            match access_mode {
                SessionAccessMode::FullAccess
                    if self.full_access && self.profile.full_access_arg.is_some() =>
                {
                    if !compacted && allow_once_option_id.is_some() {
                        PermissionReply::AllowOnce
                    } else {
                        PermissionReply::AwaitUser
                    }
                }
                SessionAccessMode::Auto | SessionAccessMode::AcceptEdits => {
                    if builtin_mcp.is_some() {
                        PermissionReply::AllowOnce
                    } else {
                        PermissionReply::AwaitUser
                    }
                }
                SessionAccessMode::Ask | SessionAccessMode::Plan => {
                    let plan_inspection = access_mode == SessionAccessMode::Plan
                        && !compacted
                        && allow_once_option_id.is_some()
                        && is_read_only_inspection_permission(&value);
                    if plan_inspection
                        || builtin_mcp
                            == Some(super::builtin_mcp::BuiltinSageMcpKind::BrowserOrAgents)
                    {
                        PermissionReply::AllowOnce
                    } else {
                        PermissionReply::AwaitUser
                    }
                }
                SessionAccessMode::ReadOnly
                | SessionAccessMode::WorkspaceWrite
                | SessionAccessMode::FullAccess => PermissionReply::Deny,
            }
        } else {
            match access_mode {
                SessionAccessMode::ReadOnly
                    if !compacted
                        && allow_once_option_id.is_some()
                        && is_read_only_inspection_permission(&value) =>
                {
                    PermissionReply::AllowOnce
                }
                SessionAccessMode::WorkspaceWrite => {
                    if builtin_mcp.is_some()
                        || (!compacted
                            && allow_once_option_id.is_some()
                            && workspace_edit_target(&value, &self.workspace_root))
                    {
                        PermissionReply::AllowOnce
                    } else {
                        PermissionReply::AwaitUser
                    }
                }
                SessionAccessMode::Ask
                    if builtin_mcp
                        == Some(super::builtin_mcp::BuiltinSageMcpKind::BrowserOrAgents) =>
                {
                    PermissionReply::AllowOnce
                }
                SessionAccessMode::Ask => PermissionReply::AwaitUser,
                _ => PermissionReply::Deny,
            }
        };
        if reply == PermissionReply::Deny {
            match active
                .translator
                .translate_permission_request_value_with_roots(
                    value.clone(),
                    &workspace_roots(&self.workspace_root, &self.additional_roots),
                ) {
                Ok(_) => {}
                Err(super::super::super::translator::TranslationError::PermissionLimit) => {
                    return auto_cancel_permission(&wire_id, Vec::new());
                }
                Err(_) => return Err(AdapterRuntimeError::MandatoryDenyTeardown),
            }
        }
        let mut published = Vec::new();
        let coalesced = active.coalescer.drain();
        if !coalesced.is_empty() {
            published.extend(self.translate_events(coalesced)?);
        }
        let active = self.active.as_mut().or_teardown()?;
        if reply != PermissionReply::Deny {
            let translated = match active
                .translator
                .translate_permission_request_value_with_roots(
                    value.clone(),
                    &workspace_roots(&self.workspace_root, &self.additional_roots),
                ) {
                Ok(events) => events,
                Err(super::super::super::translator::TranslationError::PermissionLimit) => {
                    return auto_cancel_permission(&wire_id, published);
                }
                Err(_) => return Err(AdapterRuntimeError::MandatoryDenyTeardown),
            };
            let mut saw_permission = false;
            for event in translated {
                match event {
                    StandardEvent::Item {
                        external_key,
                        lifecycle,
                        tool_state,
                        payload: mut payload @ NormalizedPayload::PermissionRequest { .. },
                    } => {
                        let _ = (external_key, lifecycle, tool_state);
                        saw_permission = true;
                        if let NormalizedPayload::PermissionRequest { summary, .. } = &mut payload
                            && let Some(edit) = summary.as_str().strip_prefix("Edit ")
                            && asks_for_new_file(&value, &self.workspace_root)
                            && let Ok(create) =
                                SafeText::new("permissionSummary", format!("Create {edit}"))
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
                    StandardEvent::Item {
                        external_key,
                        lifecycle,
                        tool_state,
                        payload,
                    } => {
                        published.push(SharedEvent::Item {
                            id: self.item_identity(external_key)?,
                            lifecycle,
                            tool_state,
                            payload,
                        });
                    }
                    _ => return Err(AdapterRuntimeError::MandatoryDenyTeardown),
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
                match reply {
                    PermissionReply::Deny => reject_once_option_id.as_deref(),
                    _ => allow_once_option_id.as_deref(),
                },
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
                reject_once_option_id,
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
}

fn auto_cancel_permission(
    wire_id: &Value,
    published: Vec<SharedEvent>,
) -> Result<AdapterBatch, AdapterRuntimeError> {
    let reply = json!({"jsonrpc":"2.0","id":wire_id,"result":{"outcome":{"outcome":"cancelled"}}});
    AdapterBatch::new(
        published,
        vec![sage_acp_core::AdapterEgress::new(
            outbound(reply)?,
            sage_acp_core::EgressToken::harness_reply(sage_acp_core::HarnessReplyKind::Rejected),
        )],
    )
}

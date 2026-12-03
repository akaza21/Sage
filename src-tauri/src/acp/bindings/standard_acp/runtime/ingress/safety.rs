use serde_json::Value;

use crate::acp::bindings::adapter::{
    AdapterBatch, AdapterEvent as SharedEvent, AdapterRuntimeError,
    ResourceMapper as SharedResourceMapper,
};
use sage_acp_protocol::{
    contract::SafeText,
    intent::{NormalizedPayload, ToolCategory},
    lifecycle::{ToolState, TurnState},
};

use super::super::super::translator::AdapterEvent as StandardEvent;
use super::super::{PermissionReply, PermissionState, StandardAcpRuntime, map_translation};
use super::created_file::attach_completed_created_file;
use super::{MapperBridge, unsupported};

impl StandardAcpRuntime {
    pub(in super::super) fn ingest_notification(
        &mut self,
        mut value: Value,
        resources: &dyn SharedResourceMapper,
        request_digest: Option<[u8; 32]>,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        if self.safety_alerted {
            return AdapterBatch::new(vec![SharedEvent::IgnoredLate], Vec::new());
        }
        if value.get("id").is_some() {
            if self.is_elicitation(&value) {
                return self
                    .ingest_elicitation(value, request_digest.ok_or(AdapterRuntimeError::Frame)?);
            }
            if value.get("method").and_then(Value::as_str) != Some("session/request_permission") {
                return self.ingest_client_fs_request(value);
            }
            return self.ingest_permission_request(
                value,
                request_digest.ok_or(AdapterRuntimeError::Frame)?,
            );
        }
        let method = value
            .get("method")
            .and_then(Value::as_str)
            .ok_or(AdapterRuntimeError::Frame)?;
        if method != "session/update" {
            return AdapterBatch::new(
                vec![SharedEvent::Unsupported(unsupported(
                    self.profile.agent_label,
                    method,
                )?)],
                Vec::new(),
            );
        }
        // Session metadata can arrive after the prompt has completed. Consume
        // it before the turn translator, retaining the bound session identity.
        if value["params"]["update"]["sessionUpdate"] == "session_info_update" {
            let active = self.active.as_ref().ok_or(AdapterRuntimeError::Frame)?;
            if value["params"]["sessionId"].as_str() != Some(active.external_id.as_str()) {
                return Err(AdapterRuntimeError::Frame);
            }
            let event = match value["params"]["update"].get("title") {
                None => None,
                Some(Value::Null) => {
                    Some(crate::acp::bindings::session_title::harness_title_cleared())
                }
                Some(Value::String(title)) => {
                    crate::acp::bindings::session_title::harness_title_event(title)
                }
                Some(_) => return Err(AdapterRuntimeError::Frame),
            };
            return AdapterBatch::new(
                vec![match event {
                    Some(event) => SharedEvent::Session {
                        id: self.session_identity(active.external_id.clone()),
                        event,
                    },
                    None => SharedEvent::Absorbed,
                }],
                Vec::new(),
            );
        }
        if let Some(active) = self.active.as_mut()
            && crate::acp::bindings::standard_acp::surface::update_commands(
                &value,
                active.external_id.as_str(),
                &mut active.commands,
            )?
        {
            return AdapterBatch::new(vec![SharedEvent::Absorbed], Vec::new());
        }
        let turn_request_id = self
            .active
            .as_ref()
            .and_then(|active| active.turn.as_ref())
            .map(|turn| turn.request_id);
        self.observe_artifact_tool_update(&value);
        attach_completed_created_file(&mut value, &self.permissions, turn_request_id);
        let active = self.active.as_mut().ok_or(AdapterRuntimeError::Frame)?;
        let events = active
            .translator
            .translate_notification_value(value, &MapperBridge(resources))
            .map_err(map_translation)?;
        let access_mode = active.turn.as_ref().map(|turn| turn.access_mode);
        let unexpected_completion = events.iter().any(|event| {
            let StandardEvent::Item {
                external_key,
                tool_state: Some(ToolState::Completed),
                payload: NormalizedPayload::ToolCall { category, .. },
                ..
            } = event
            else {
                return false;
            };
            if matches!(
                category,
                ToolCategory::Read | ToolCategory::Search | ToolCategory::Think
            ) {
                return false;
            }
            match access_mode {
                Some(
                    sage_acp_protocol::access_mode::SessionAccessMode::ReadOnly
                    | sage_acp_protocol::access_mode::SessionAccessMode::AcceptEdits
                    | sage_acp_protocol::access_mode::SessionAccessMode::Plan
                    | sage_acp_protocol::access_mode::SessionAccessMode::Auto
                    | sage_acp_protocol::access_mode::SessionAccessMode::FullAccess,
                ) => true,
                Some(sage_acp_protocol::access_mode::SessionAccessMode::WorkspaceWrite)
                | Some(sage_acp_protocol::access_mode::SessionAccessMode::Ask) => {
                    !self.permissions.values().any(|record| {
                        record.tool_id == external_key.as_str()
                            && matches!(
                                record.reply,
                                PermissionReply::AllowOnce | PermissionReply::AllowAlways
                            )
                            && record.state == PermissionState::Written
                    })
                }
                _ => false,
            }
        });
        if unexpected_completion {
            let cancel = self.cancel()?;
            self.safety_alerted = true;
            self.close_pending = true;
            let (code, mode) = match access_mode {
                Some(sage_acp_protocol::access_mode::SessionAccessMode::WorkspaceWrite) => {
                    ("workspaceWriteSafetyViolation", "WorkspaceWrite")
                }
                Some(sage_acp_protocol::access_mode::SessionAccessMode::Ask) => {
                    ("askSafetyViolation", "Ask mode")
                }
                _ => ("readOnlySafetyViolation", "Read-only"),
            };
            let message = format!(
                "{} completed a non-read tool without Sage approval in {mode}. The Turn was stopped; inspect the Project for changes.",
                self.profile.agent_label
            );
            return AdapterBatch::new(
                vec![
                    SharedEvent::Error(NormalizedPayload::Error {
                        kind: None,
                        code: SafeText::new("errorCode", code)
                            .map_err(|_| AdapterRuntimeError::Frame)?,
                        message: SafeText::new("errorMessage", &message)
                            .map_err(|_| AdapterRuntimeError::Frame)?,
                        retryable: false,
                    }),
                    SharedEvent::Turn {
                        id: self.turn_identity()?,
                        state: TurnState::Failed,
                    },
                ],
                vec![cancel],
            );
        }
        let mut all = std::mem::take(&mut self.deferred);
        all.extend(events);
        self.translate(all)
    }

    fn observe_artifact_tool_update(&mut self, value: &Value) {
        let Some(capability) = self.artifact_capability.as_deref() else {
            return;
        };
        let update = &value["params"]["update"];
        let kind = update.get("sessionUpdate").and_then(Value::as_str);
        if !matches!(kind, Some("tool_call" | "tool_call_update")) {
            return;
        }
        let Some(tool_call_id) = update.get("toolCallId").and_then(Value::as_str) else {
            return;
        };
        let tool_name = update
            .get("title")
            .and_then(Value::as_str)
            .or_else(|| update.pointer("/_meta/toolName").and_then(Value::as_str))
            .or_else(|| {
                update
                    .pointer("/_meta/claudeCode/toolName")
                    .and_then(Value::as_str)
            })
            .unwrap_or_default();
        if let Some(raw_input) = update.get("rawInput") {
            self.artifact_stream.observe_raw_input(
                tool_call_id,
                tool_name,
                raw_input,
                Some(capability),
            );
        }
        if matches!(
            update.get("status").and_then(Value::as_str),
            Some("completed" | "failed" | "cancelled")
        ) {
            self.artifact_stream
                .finish_tool(tool_call_id, Some(capability));
        }
    }
}

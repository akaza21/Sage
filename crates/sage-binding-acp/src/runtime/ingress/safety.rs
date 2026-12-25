use serde_json::Value;

use sage_acp_core::{
    AdapterBatch, AdapterEvent as SharedEvent, AdapterRuntimeError,
    ResourceMapper as SharedResourceMapper,
};
use sage_acp_protocol::{
    contract::SafeText,
    intent::{NormalizedPayload, ToolCategory},
    lifecycle::{ToolState, TurnState, TurnTerminalReason},
};

use super::super::super::translator::AdapterEvent as StandardEvent;
use super::super::{PermissionReply, PermissionState, StandardAcpRuntime, map_translation};
use super::created_file::attach_completed_created_file;
use super::{MapperBridge, unsupported};

const STOPPED_FOR_SAFETY: &str = "Sage stopped this turn because the agent used a tool you had not approved. Check the project for changes.";

impl StandardAcpRuntime {
    pub(in super::super) fn ingest_notification(
        &mut self,
        mut value: Value,
        resources: &dyn SharedResourceMapper,
        request_digest: Option<[u8; 32]>,
        compacted: bool,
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
                compacted,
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
        if self.active.is_none()
            && let Some(expected_id) = self.loading_session_id().map(str::to_owned)
        {
            if value["params"]["sessionId"].as_str() != Some(expected_id.as_str()) {
                return Err(AdapterRuntimeError::Frame);
            }
            let _ =
                sage_acp_core::update_commands(&value, &expected_id, &mut self.loading_commands)?;
            return AdapterBatch::new(vec![SharedEvent::Absorbed], Vec::new());
        }
        let update_kind = value["params"]["update"]["sessionUpdate"].as_str();
        if update_kind == Some("config_option_update") {
            return self.handle_config_option_update(&value);
        }
        if update_kind == Some("current_mode_update") {
            return self.handle_current_mode_update(&value);
        }
        if update_kind == Some("session_info_update") {
            let active = self.active.as_ref().ok_or(AdapterRuntimeError::Frame)?;
            if value["params"]["sessionId"].as_str() != Some(active.external_id.as_str()) {
                return Err(AdapterRuntimeError::Frame);
            }
            let mut batch_events = Vec::new();
            if self.profile.accept_session_info_title {
                match value["params"]["update"].get("title") {
                    None => {}
                    Some(Value::Null) => batch_events.push(SharedEvent::Session {
                        id: self.session_identity(active.external_id.clone()),
                        event: sage_acp_core::harness_title_cleared(),
                    }),
                    Some(Value::String(title)) => {
                        if let Some(event) = sage_acp_core::harness_title_event(title) {
                            batch_events.push(SharedEvent::Session {
                                id: self.session_identity(active.external_id.clone()),
                                event,
                            });
                        }
                    }
                    Some(_) => return Err(AdapterRuntimeError::Frame),
                }
            }
            if let Some(focus) = value["params"]["update"]
                .get("focus")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|text| !text.is_empty())
                && let Ok(events) = crate::translator::focus_activity_event(
                    focus,
                    sage_acp_protocol::intent::session_event::SessionActivityState::Running,
                )
            {
                for event in events {
                    if let StandardEvent::Session(session_event) = event {
                        batch_events.push(SharedEvent::Session {
                            id: self.session_identity(active.external_id.clone()),
                            event: session_event,
                        });
                    }
                }
            }
            if batch_events.is_empty() {
                batch_events.push(SharedEvent::Absorbed);
            }
            return AdapterBatch::new(batch_events, Vec::new());
        }
        if let Some(active) = self.active.as_mut()
            && sage_acp_core::update_commands(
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
        let named_paths = self.paths_named_by_tool(&value);
        let active = self.active.as_mut().ok_or(AdapterRuntimeError::Frame)?;
        let events = active
            .translator
            .translate_notification_value(value, &MapperBridge(resources))
            .map_err(map_translation)?;
        if let Some((turn, paths)) = active.turn.as_mut().zip(named_paths) {
            turn.remember_paths(paths);
        }
        let events = if self.profile.capability_ceiling.coalesce_streaming_deltas {
            active.coalescer.push(events, std::time::Instant::now())
        } else {
            events
        };
        let access_mode = active.turn.as_ref().map(|turn| turn.access_mode);
        let own_files_root = self.own_files_root.as_deref();
        let unexpected_completion = events.iter().find(|event| {
            let (external_key, category, side_effect) = match event {
                StandardEvent::Item {
                    external_key,
                    tool_state: Some(ToolState::Completed),
                    payload:
                        NormalizedPayload::ToolCall {
                            category,
                            execution,
                            ..
                        },
                    ..
                } => (external_key, *category, execution.side_effect),
                StandardEvent::Item {
                    external_key,
                    lifecycle: sage_acp_protocol::lifecycle::ItemLifecycle::Completed,
                    payload: NormalizedPayload::Collaboration { agent_states, .. },
                    ..
                }
                | StandardEvent::ChildThreadItem {
                    external_key,
                    lifecycle: sage_acp_protocol::lifecycle::ItemLifecycle::Completed,
                    payload: NormalizedPayload::Collaboration { agent_states, .. },
                    ..
                } if agent_states
                    .as_slice()
                    .iter()
                    .any(|(_, state)| state.as_str() == "completed") =>
                {
                    (external_key, ToolCategory::Subagent, false)
                }
                _ => return false,
            };
            if matches!(
                category,
                ToolCategory::Read
                    | ToolCategory::List
                    | ToolCategory::Search
                    | ToolCategory::Think
            ) {
                return false;
            }
            let has_written_permission = self.permissions.values().any(|record| {
                record.tool_id == external_key.as_str()
                    && matches!(
                        record.reply,
                        PermissionReply::AllowOnce | PermissionReply::AllowAlways
                    )
                    && record.state == PermissionState::Written
            });
            let has_written_elicitation =
                matches!(category, ToolCategory::Other | ToolCategory::Think)
                    && self.elicitations.values().any(|intent| {
                        intent.admits_tool_completion(external_key.as_str(), turn_request_id)
                    });
            let writes_own_file = matches!(category, ToolCategory::Edit | ToolCategory::Create)
                && active.turn.as_ref().is_some_and(|turn| {
                    turn.own_file_of(
                        own_files_root,
                        active.external_id.as_str(),
                        external_key.as_str(),
                    )
                    .is_some()
                });
            let has_written_approval =
                has_written_permission || has_written_elicitation || writes_own_file;
            let unapproved_bound_request = self.permissions.values().any(|record| {
                record.tool_id == external_key.as_str()
                    && Some(record.turn_request_id) == turn_request_id
                    && !(matches!(
                        record.reply,
                        PermissionReply::AllowOnce | PermissionReply::AllowAlways
                    ) && record.state == PermissionState::Written)
            }) || (!has_written_elicitation
                && self
                    .elicitations
                    .values()
                    .any(|intent| intent.bound_to_tool(external_key.as_str())));
            let is_builtin_sage_mcp = category == ToolCategory::Mcp
                && super::builtin_mcp::is_tracked_builtin_sage_mcp(
                    &active.translator,
                    external_key.as_str(),
                );
            if self.profile.mode_governed_access {
                match access_mode {
                    Some(sage_acp_protocol::access_mode::SessionAccessMode::FullAccess)
                        if self.full_access && self.profile.full_access_arg.is_some() =>
                    {
                        false
                    }
                    Some(sage_acp_protocol::access_mode::SessionAccessMode::Auto) => {
                        unapproved_bound_request
                    }
                    Some(sage_acp_protocol::access_mode::SessionAccessMode::AcceptEdits) => {
                        unapproved_bound_request
                            || ((matches!(
                                category,
                                ToolCategory::Delete | ToolCategory::Move | ToolCategory::Execute
                            ) || side_effect)
                                && !has_written_approval)
                    }
                    Some(
                        sage_acp_protocol::access_mode::SessionAccessMode::Ask
                        | sage_acp_protocol::access_mode::SessionAccessMode::Plan,
                    ) => {
                        unapproved_bound_request
                            || ((matches!(
                                category,
                                ToolCategory::Edit
                                    | ToolCategory::Create
                                    | ToolCategory::Delete
                                    | ToolCategory::Move
                                    | ToolCategory::Execute
                            ) || side_effect)
                                && !has_written_approval)
                    }
                    Some(
                        sage_acp_protocol::access_mode::SessionAccessMode::ReadOnly
                        | sage_acp_protocol::access_mode::SessionAccessMode::WorkspaceWrite
                        | sage_acp_protocol::access_mode::SessionAccessMode::FullAccess,
                    ) => true,
                    None => false,
                }
            } else {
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
                        !has_written_approval && !(is_builtin_sage_mcp && !unapproved_bound_request)
                    }
                    _ => false,
                }
            }
        });
        if let Some(completion) = unexpected_completion {
            let tool = match completion {
                StandardEvent::Item {
                    payload: NormalizedPayload::ToolCall { label, .. },
                    ..
                } => format!(" ({})", label.as_str()),
                _ => String::new(),
            };
            if let Some(active) = self.active.as_mut() {
                active.coalescer.clear();
            }
            let cancel = self.cancel()?;
            self.safety_alerted = true;
            self.close_pending = true;
            let (code, mode) = match access_mode {
                Some(sage_acp_protocol::access_mode::SessionAccessMode::WorkspaceWrite) => {
                    ("workspaceWriteSafetyViolation", "WorkspaceWrite")
                }
                Some(sage_acp_protocol::access_mode::SessionAccessMode::AcceptEdits) => {
                    ("acceptEditsSafetyViolation", "AcceptEdits mode")
                }
                Some(sage_acp_protocol::access_mode::SessionAccessMode::Plan) => {
                    ("planSafetyViolation", "Plan mode")
                }
                Some(sage_acp_protocol::access_mode::SessionAccessMode::Ask) => {
                    ("askSafetyViolation", "Supervised")
                }
                _ => ("readOnlySafetyViolation", "Read-only"),
            };
            let message = format!(
                "{} completed a non-read tool{tool} without Sage approval in {mode}. The Turn was stopped; inspect the Project for changes.",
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
                        reason: None,
                    }),
                    SharedEvent::TerminalReason {
                        id: self.turn_identity()?,
                        reason: TurnTerminalReason::Other,
                        message: SafeText::new("errorMessage", &message).ok(),
                        remediation: Some(STOPPED_FOR_SAFETY),
                        resets_at_ms: None,
                    },
                    SharedEvent::Turn {
                        id: self.turn_identity()?,
                        state: TurnState::Failed,
                    },
                ],
                vec![cancel],
            );
        }
        self.remember_plan(&events);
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
            .get("name")
            .and_then(Value::as_str)
            .or_else(|| update.get("title").and_then(Value::as_str))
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

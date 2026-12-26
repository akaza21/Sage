use serde_json::Value;

use sage_acp_core::{
    AdapterBatch, AdapterEvent as SharedEvent, AdapterRuntimeError, MessageFields, OrAdapterError,
    ResourceMapper as SharedResourceMapper,
};
use sage_acp_protocol::{
    access_mode::SessionAccessMode,
    contract::SafeText,
    intent::{NormalizedPayload, ToolCategory, session_event::SessionActivityState},
    lifecycle::{ItemLifecycle, ToolState, TurnState, TurnTerminalReason},
};

use super::super::super::translator::{AdapterEvent as StandardEvent, focus_activity_event};
use super::super::{StandardAcpRuntime, map_translation, telling};
use super::builtin_mcp::is_tracked_builtin_sage_mcp;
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
            return telling(SharedEvent::IgnoredLate);
        }
        if value.get("id").is_some() {
            if self.is_elicitation(&value) {
                return self.ingest_elicitation(value, request_digest.or_frame()?);
            }
            if value.text("method") != Some("session/request_permission") {
                return self.ingest_client_fs_request(value);
            }
            return self.ingest_permission_request(value, request_digest.or_frame()?, compacted);
        }
        let method = value.text("method").or_frame()?;
        if method != "session/update" {
            let unsupported = unsupported(self.profile.agent_label, method)?;
            return telling(SharedEvent::Unsupported(unsupported));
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
        match value["params"]["update"]["sessionUpdate"].as_str() {
            Some("config_option_update") => return self.handle_config_option_update(&value),
            Some("current_mode_update") => return self.handle_current_mode_update(&value),
            Some("session_info_update") => return self.handle_session_info_update(&value),
            _ => {}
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
        let turn_request_id = self.turn().map(|turn| turn.request_id);
        self.observe_artifact_tool_update(&value);
        attach_completed_created_file(&mut value, &self.permissions, turn_request_id);
        let named_paths = self.paths_named_by_tool(&value);
        let active = self.active.as_mut().or_frame()?;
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
        if let Some(completion) = events.iter().find(|event| self.is_unapproved(event)) {
            return self.stop_for_safety(completion);
        }
        self.remember_plan(&events);
        let mut all = std::mem::take(&mut self.deferred);
        all.extend(events);
        self.translate(all)
    }

    fn handle_session_info_update(
        &mut self,
        value: &Value,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        self.active_id_for_update(value)?;
        let update = &value["params"]["update"];
        let mut events = Vec::new();
        if self.profile.accept_session_info_title {
            match update.get("title") {
                None => {}
                Some(Value::Null) => events.push(sage_acp_core::harness_title_cleared()),
                Some(Value::String(title)) => {
                    events.extend(sage_acp_core::harness_title_event(title));
                }
                Some(_) => return Err(AdapterRuntimeError::Frame),
            }
        }
        if let Some(focus) = update
            .text("focus")
            .map(str::trim)
            .filter(|text| !text.is_empty())
            && let Ok(activity) = focus_activity_event(focus, SessionActivityState::Running)
        {
            events.extend(activity.into_iter().filter_map(|event| match event {
                StandardEvent::Session(event) => Some(event),
                _ => None,
            }));
        }
        if events.is_empty() {
            return telling(SharedEvent::Absorbed);
        }
        let events = events.into_iter().map(|event| self.session_event(event));
        AdapterBatch::new(events.collect::<Result<_, _>>()?, Vec::new())
    }

    fn is_unapproved(&self, event: &StandardEvent) -> bool {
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
            } => (external_key.as_str(), *category, execution.side_effect),
            StandardEvent::Item {
                external_key,
                lifecycle: ItemLifecycle::Completed,
                payload: NormalizedPayload::Collaboration { agent_states, .. },
                ..
            }
            | StandardEvent::ChildThreadItem {
                external_key,
                lifecycle: ItemLifecycle::Completed,
                payload: NormalizedPayload::Collaboration { agent_states, .. },
                ..
            } if agent_states
                .as_slice()
                .iter()
                .any(|(_, state)| state.as_str() == "completed") =>
            {
                (external_key.as_str(), ToolCategory::Subagent, false)
            }
            _ => return false,
        };
        if matches!(
            category,
            ToolCategory::Read | ToolCategory::List | ToolCategory::Search | ToolCategory::Think
        ) {
            return false;
        }
        let Some((active, turn)) = self
            .active
            .as_ref()
            .and_then(|active| Some((active, active.turn.as_ref()?)))
        else {
            return false;
        };
        let answered = category == ToolCategory::Other
            && self
                .elicitations
                .values()
                .any(|intent| intent.admits_tool_completion(external_key, Some(turn.request_id)));
        let writes = matches!(category, ToolCategory::Edit | ToolCategory::Create);
        let own_files_root = self.own_files_root.as_deref();
        let approved = answered
            || self
                .permissions
                .values()
                .any(|record| record.tool_id == external_key && record.allow_written())
            || (writes
                && turn
                    .own_file_of(own_files_root, active.external_id.as_str(), external_key)
                    .is_some());
        let refused = self.permissions.values().any(|record| {
            record.tool_id == external_key
                && record.turn_request_id == turn.request_id
                && !record.allow_written()
        }) || (!answered
            && self
                .elicitations
                .values()
                .any(|intent| intent.bound_to_tool(external_key)));
        let changes = side_effect
            || matches!(
                category,
                ToolCategory::Delete | ToolCategory::Move | ToolCategory::Execute
            );
        match (self.profile.mode_governed_access, turn.access_mode) {
            (true, SessionAccessMode::FullAccess) => !self.full_access,
            (true, SessionAccessMode::Auto) => refused,
            (true, SessionAccessMode::AcceptEdits) => refused || (changes && !approved),
            (true, SessionAccessMode::Ask | SessionAccessMode::Plan) => {
                refused || ((changes || writes) && !approved)
            }
            (false, SessionAccessMode::WorkspaceWrite | SessionAccessMode::Ask) => {
                !approved
                    && (refused
                        || category != ToolCategory::Mcp
                        || !is_tracked_builtin_sage_mcp(&active.translator, external_key))
            }
            _ => true,
        }
    }

    fn stop_for_safety(
        &mut self,
        completion: &StandardEvent,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        let tool = match completion {
            StandardEvent::Item {
                payload: NormalizedPayload::ToolCall { label, .. },
                ..
            } => format!(" ({})", label.as_str()),
            _ => String::new(),
        };
        let mode = self
            .turn()
            .map_or(SessionAccessMode::ReadOnly, |turn| turn.access_mode);
        if let Some(active) = self.active.as_mut() {
            active.coalescer.clear();
        }
        let cancel = self.cancel()?;
        self.safety_alerted = true;
        self.close_pending = true;
        let code = match mode {
            SessionAccessMode::WorkspaceWrite => "workspaceWriteSafetyViolation",
            SessionAccessMode::AcceptEdits => "acceptEditsSafetyViolation",
            SessionAccessMode::Plan => "planSafetyViolation",
            SessionAccessMode::Ask => "askSafetyViolation",
            _ => "readOnlySafetyViolation",
        };
        let message = format!(
            "{} completed a non-read tool{tool} without Sage approval in {}. The Turn was stopped; inspect the Project for changes.",
            self.profile.agent_label,
            mode.label()
        );
        AdapterBatch::new(
            vec![
                SharedEvent::Error(NormalizedPayload::Error {
                    kind: None,
                    code: SafeText::new("errorCode", code).or_frame()?,
                    message: SafeText::new("errorMessage", &message).or_frame()?,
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
        )
    }

    fn observe_artifact_tool_update(&mut self, value: &Value) {
        let Some(capability) = self.artifact_capability.as_deref() else {
            return;
        };
        let update = &value["params"]["update"];
        let kind = update.text("sessionUpdate");
        if !matches!(kind, Some("tool_call" | "tool_call_update")) {
            return;
        }
        let Some(tool_call_id) = update.text("toolCallId") else {
            return;
        };
        let tool_name = update
            .text("name")
            .or_else(|| update.text("title"))
            .or_else(|| update.pointer("/_meta/toolName").and_then(Value::as_str))
            .or_else(|| {
                update
                    .pointer("/_meta/claudeCode/toolName")
                    .and_then(Value::as_str)
            })
            .unwrap_or_default();
        if matches!(
            update.text("status"),
            Some("completed" | "failed" | "cancelled")
        ) {
            self.artifact_stream.finish_tool(tool_call_id, None);
        } else if let Some(raw_input) = update.get("rawInput") {
            self.artifact_stream
                .observe_raw_input(tool_call_id, tool_name, raw_input, capability);
        }
    }
}

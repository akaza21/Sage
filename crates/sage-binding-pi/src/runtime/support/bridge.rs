use super::super::{DenyStage, PiRuntime};
use crate::{
    bridge::{Bridge, Pending, Refusal, files, write},
    translator::{BRIDGE_WRITE_METHOD, PendingUiRequest},
};
use sage_acp_core::{
    AdapterBatch, AdapterEgress, AdapterEvent, AdapterRuntimeError, EgressResolution, EgressToken,
    Frame, OutboundFrame, request_payload_digest,
};
use sage_acp_protocol::{
    access_mode::SessionAccessMode,
    contract::{SafeText, SageServerRequestId},
    file_diff::{PairAdmission, admit_pair},
    intent::{
        ExternalId, FileChangeFacts, FileChangeOperation, NormalizedPayload, SafeResourceLocation,
    },
    lifecycle::{ItemLifecycle, ServerRequestState},
    permissions::PermissionDecision,
};
use serde_json::{Value, json};

pub(super) fn reply(
    id: &str,
    value: &str,
    token: EgressToken,
) -> Result<AdapterEgress, AdapterRuntimeError> {
    let bytes = serde_json::to_vec(&json!({"type":"extension_ui_response", "id":id,"value":value}))
        .map_err(|_| AdapterRuntimeError::Frame)?;
    Ok(AdapterEgress::new(
        OutboundFrame::new(bytes).map_err(|_| AdapterRuntimeError::Frame)?,
        token,
    ))
}

impl PiRuntime {
    pub fn enable_bridge(&mut self, workspace: sage_workspace::Workspace) {
        self.bridge = Some(Bridge::new(workspace));
        self.translator.bridge_tools = true;
    }

    pub(crate) fn enable_bridge_for_root(
        &mut self,
        root: &sage_project::ProjectRootAuthority,
    ) -> Result<(), AdapterRuntimeError> {
        let (project, _, root_id) = root.scope();
        let workspace = sage_workspace::Workspace::open_registered_root(
            project.as_str(),
            root_id.as_str(),
            root.as_path(),
        )
        .map_err(|_| AdapterRuntimeError::LaunchUnavailable)?;
        self.enable_bridge(workspace);
        Ok(())
    }

    pub(in crate::runtime) fn begin_bridge_turn(&mut self, mode: SessionAccessMode) {
        if let Some(bridge) = self.bridge.as_mut() {
            bridge.begin_turn(mode);
        }
    }

    pub(in crate::runtime) fn discard_bridge_edit(&mut self) {
        if let Some(bridge) = self.bridge.as_mut() {
            bridge.pending = None;
        }
    }

    pub(in crate::runtime) fn ingest_bridge(
        &mut self,
        value: &Value,
        frame: &Frame,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        let id = value
            .get("id")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty() && id.len() <= 512)
            .ok_or(AdapterRuntimeError::Frame)?;
        crate::decode::validate_opaque_text(id, 512).map_err(|_| AdapterRuntimeError::Frame)?;
        let refused = |refusal: Refusal| {
            AdapterBatch::new(
                Vec::new(),
                vec![reply(
                    id,
                    refusal.message(),
                    EgressToken::protocol_notification(),
                )?],
            )
        };
        let title = value.get("title").and_then(Value::as_str).unwrap_or("");
        let body = value
            .get("placeholder")
            .and_then(Value::as_str)
            .unwrap_or("");
        if value.get("method").and_then(Value::as_str) != Some("input") {
            return refused(Refusal::Unsupported);
        }
        if self.active_turn.is_none() || self.poisoned {
            return refused(Refusal::Inactive);
        }
        match title {
            "sage.pi.artifact.v1" => return self.ingest_artifact_bridge(id, body),
            "sage.pi.agents.v1" => return self.ingest_agents_bridge(id, body),
            _ => {}
        }
        let Some(bridge) = self.bridge.as_mut() else {
            return refused(Refusal::Unsupported);
        };
        if bridge.writes >= 32 {
            return refused(Refusal::WriteLimit);
        }
        if title == "sage.pi.prepare.v1" {
            if body.len() > files::MAX_BYTES {
                return refused(Refusal::TooLarge);
            }
            let Ok(request) = serde_json::from_str::<files::Request>(body) else {
                return refused(Refusal::Unsupported);
            };
            if bridge.mode == SessionAccessMode::ReadOnly
                && (!request.is_extension() || request.tool == "powershell")
            {
                return refused(Refusal::ReadOnly);
            }
            if bridge.used.contains(&request.tool_call_id) {
                return refused(Refusal::Replayed);
            }
            if bridge.pending.is_some() || self.deny.is_some() {
                return refused(Refusal::Busy);
            }
            if !self
                .active_turn
                .as_ref()
                .is_some_and(|turn| turn.tools.contains_key(&request.tool_call_id))
            {
                return refused(Refusal::Unsupported);
            }
            if bridge.used.len() >= 32 {
                return refused(Refusal::WriteLimit);
            }
            // Proven read-only by the shared fail-closed classifier: Workspace edits runs it unasked.
            let unasked = bridge.mode == SessionAccessMode::WorkspaceWrite
                && (request.args["command"].as_str())
                    .is_some_and(|command| !sage_acp_core::shell_command_may_mutate(command));
            let prepared = match files::prepare(&bridge.workspace, request) {
                Ok(prepared) => prepared,
                Err(refusal) => return refused(refusal),
            };
            bridge.used.insert(prepared.tool_id().to_owned());
            if unasked && matches!(prepared, files::Prepared::Shell(_)) {
                let approved = reply(id, "approved", EgressToken::protocol_notification())?;
                return AdapterBatch::new(Vec::new(), vec![approved]);
            }
            bridge.pending = Some(Pending {
                request_id: id.into(),
                prepared,
                approved: false,
                written: false,
            });
            self.translator.remember_pending_ui(PendingUiRequest {
                id: id.into(),
                method: BRIDGE_WRITE_METHOD.into(),
                form: None,
                received_at: std::time::Instant::now(),
                timeout_ms: None,
                digest: request_payload_digest(frame).map_err(|_| AdapterRuntimeError::Frame)?,
            });
            let event = self.permission_event(
                id.into(),
                request_payload_digest(frame).map_err(|_| AdapterRuntimeError::Frame)?,
            )?;
            if let AdapterEvent::PermissionRequest { payload, .. } = &event
                && !sage_acp_core::permission_payload_fits(payload)
            {
                self.discard_bridge_edit();
                self.translator.take_pending_ui();
                self.deny = None;
                return refused(Refusal::TooLarge);
            }
            let events = self.gated_tool_item()?.into_iter().chain([event]);
            return AdapterBatch::new(events.collect(), Vec::new());
        }
        if title == "sage.pi.withdraw.v1" {
            return self.withdraw_bridge_edit(id, body);
        }
        if title != "sage.pi.commit.v1" {
            return refused(Refusal::Unsupported);
        }
        if bridge.mode == SessionAccessMode::ReadOnly {
            return refused(Refusal::ReadOnly);
        }
        let Some(pending) = bridge.pending.take() else {
            return refused(Refusal::NotApproved);
        };
        let files::Prepared::Edit(edit) = pending.prepared else {
            return refused(Refusal::NotApproved);
        };
        if !pending.approved || !pending.written || edit.tool_id != body {
            return refused(Refusal::NotApproved);
        }
        if !self
            .active_turn
            .as_ref()
            .is_some_and(|turn| turn.tools.contains_key(&edit.tool_id))
        {
            return refused(Refusal::Inactive);
        }
        let root_id = sage_acp_protocol::contract::SageRootId::parse(bridge.workspace.root_id())
            .map_err(|_| AdapterRuntimeError::Frame)?;
        let resource =
            sage_acp_protocol::intent::SafeResourceRef::new(root_id, edit.relative.clone())
                .map_err(|_| AdapterRuntimeError::Frame)?;
        let admission = admit_pair(&edit.old, &edit.new);
        if let Err(refusal) = write::commit(&bridge.workspace, &edit) {
            return refused(refusal);
        }
        bridge.writes += 1;
        let external = ExternalId::new("piFileId", format!("file-{}", edit.tool_id))
            .map_err(|_| AdapterRuntimeError::Frame)?;
        let (additions, deletions) = sage_acp_protocol::intent::line_delta(&edit.old, &edit.new);
        let verb = if edit.created { "Created" } else { "Edited" };
        let facts = FileChangeFacts {
            resource: SafeResourceLocation::Resource { resource },
            summary: SafeText::new("fileSummary", format!("{verb} {}", edit.relative))
                .map_err(|_| AdapterRuntimeError::Frame)?,
            additions: Some(additions),
            deletions: Some(deletions),
            operation: if edit.created {
                FileChangeOperation::Created
            } else {
                FileChangeOperation::Updated
            },
        };
        let events = match admission {
            PairAdmission::Admitted {
                old_bytes,
                new_bytes,
                digest,
            } => {
                let payload = NormalizedPayload::file_admitted(
                    facts,
                    0,
                    (old_bytes as u64, new_bytes as u64),
                    digest,
                );
                let item = self.item(external.clone(), ItemLifecycle::Completed, None, payload)?;
                let turn = self.turn_identity()?;
                let pair = AdapterEvent::FilePair {
                    id: self.identity(
                        external.clone(),
                        Some(turn.external_id),
                        turn.turn_client_message_id,
                    ),
                    external_item_id: external,
                    old_text: edit.old,
                    new_text: edit.new,
                };
                vec![item, pair]
            }
            PairAdmission::SummaryOnly => {
                let payload = NormalizedPayload::file_summary_only(facts, true);
                let item = self.item(external, ItemLifecycle::Completed, None, payload)?;
                vec![item]
            }
        };
        AdapterBatch::new(
            events,
            vec![reply(id, "written", EgressToken::protocol_notification())?],
        )
    }

    fn withdraw_bridge_edit(
        &mut self,
        id: &str,
        tool_id: &str,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        let answer = |value: &str| {
            AdapterBatch::new(
                Vec::new(),
                vec![reply(id, value, EgressToken::protocol_notification())?],
            )
        };
        if self
            .bridge
            .as_ref()
            .is_some_and(|bridge| bridge.approved_tool.as_deref() == Some(tool_id))
        {
            return answer("approved");
        }
        let Some(pending) = self
            .bridge
            .as_ref()
            .and_then(|bridge| bridge.pending.as_ref())
            .filter(|pending| pending.prepared.tool_id() == tool_id)
        else {
            return answer(Refusal::Unsupported.message());
        };
        if pending.approved {
            return answer("approved");
        }
        let request_id = pending.request_id.clone();
        if !self.translator.permission_waiting_for(&request_id) {
            return answer(Refusal::Denied.message());
        }
        self.discard_bridge_edit();
        self.translator.take_pending_ui();
        if self.deny.as_ref().is_some_and(|deny| {
            deny.request_id.as_str() == request_id && deny.stage == DenyStage::Prepared
        }) {
            self.deny = None;
        }
        let response = reply(
            id,
            Refusal::Withdrawn.message(),
            EgressToken::protocol_notification(),
        )?;
        let response = self.cancel_dialog_response(request_id.clone(), response.into_frame())?;
        self.questions.reply_pending = true;
        self.questions.settling = Some(request_id.clone());
        let resolved = AdapterEvent::PermissionResolved {
            turn_id: self.turn_identity()?,
            external_request_id: super::identity::external("piPermissionId", request_id)?,
            state: ServerRequestState::Cancelled,
        };
        AdapterBatch::new(vec![resolved], vec![response])
    }

    pub(in crate::runtime) fn bridge_permission(
        &mut self,
        request_id: &SageServerRequestId,
        decision: &PermissionDecision,
    ) -> Result<Option<AdapterEgress>, AdapterRuntimeError> {
        let Some(pending) = self
            .bridge
            .as_mut()
            .and_then(|b| b.pending.as_mut())
            .filter(|p| p.request_id == request_id.as_str())
        else {
            return Ok(None);
        };
        if pending.approved || !self.translator.permission_waiting_for(request_id.as_str()) {
            return Err(AdapterRuntimeError::LaterPermissionMiss);
        }
        if !matches!(
            decision,
            PermissionDecision::AllowOnce | PermissionDecision::Deny(_)
        ) {
            return Err(AdapterRuntimeError::UnsupportedCommand);
        }
        let allowed = *decision == PermissionDecision::AllowOnce;
        pending.approved = allowed;
        let tool_id = pending.prepared.tool_id().to_owned();
        if !allowed {
            if let Some(bridge) = self.bridge.as_mut() {
                bridge.declined.insert(tool_id);
            }
            if let Some(deny) = self
                .deny
                .as_mut()
                .filter(|deny| deny.request_id.as_str() == request_id.as_str())
            {
                deny.releases = true;
            }
        }
        self.translator.take_pending_ui();
        let refusal = decision.deny_reason().map_or_else(
            || Refusal::Denied.message().to_owned(),
            |reason| format!("{}. The user said:\n{reason}", Refusal::Denied.message()),
        );
        let response = reply(
            request_id.as_str(),
            if allowed { "approved" } else { &refusal },
            EgressToken::protocol_notification(),
        )?;
        sage_acp_core::resolve_later_permission(request_id, decision, Some(response))
            .map_err(|_| AdapterRuntimeError::LaterPermissionMiss)
    }

    pub(in crate::runtime) fn resolve_bridge_egress(
        &mut self,
        token: &EgressToken,
        resolution: EgressResolution,
    ) -> Result<(), AdapterRuntimeError> {
        let Some(bridge) = self.bridge.as_mut() else {
            return Ok(());
        };
        if let Some(id) = token.allow_request()
            && let Some(pending) = bridge.pending.as_mut().filter(|p| p.request_id == id)
        {
            if resolution == EgressResolution::Written {
                pending.written = true;
                if !matches!(pending.prepared, files::Prepared::Edit(_)) {
                    bridge.approved_tool = Some(pending.prepared.tool_id().to_owned());
                    bridge.pending = None;
                    return Ok(());
                }
            }
            if matches!(
                resolution,
                EgressResolution::QueueRejected
                    | EgressResolution::WriteZeroBytes
                    | EgressResolution::DeliveryUnknown
            ) {
                bridge.pending = None;
            }
        }
        if token.deny_request().is_some() {
            bridge.pending = None;
        }
        Ok(())
    }
}

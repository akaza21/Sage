use super::super::{DenyStage, PiRuntime};
use crate::{
    bridge::{Bridge, Pending, Refusal, files, write},
    translator::{BRIDGE_WRITE_METHOD, PendingUiRequest},
};
use sage_acp_core::{
    AdapterBatch, AdapterEgress, AdapterEvent, AdapterRuntimeError, EgressToken, Frame,
    MessageFields, OrAdapterError, OutboundFrame, request_payload_digest,
};
use sage_acp_protocol::{
    access_mode::SessionAccessMode,
    contract::SafeText,
    file_diff::{PairAdmission, admit_pair},
    intent::{
        ExternalId, FileChangeFacts, FileChangeOperation, NormalizedPayload, SafeResourceLocation,
    },
    lifecycle::{ItemLifecycle, ServerRequestState},
};
use serde_json::{Value, json};

pub(super) fn reply(
    id: &str,
    value: &str,
    token: EgressToken,
) -> Result<AdapterEgress, AdapterRuntimeError> {
    let bytes = serde_json::to_vec(&json!({"type":"extension_ui_response", "id":id,"value":value}))
        .or_frame()?;
    Ok(AdapterEgress::new(
        OutboundFrame::new(bytes).or_frame()?,
        token,
    ))
}

pub(super) fn refused_reply(id: &str, message: &str) -> Result<AdapterBatch, AdapterRuntimeError> {
    let payload = serde_json::to_string(&json!({ "ok": false, "error": message })).or_frame()?;
    AdapterBatch::new(
        Vec::new(),
        vec![reply(id, &payload, EgressToken::protocol_notification())?],
    )
    .or_frame()
}

impl PiRuntime {
    pub(super) fn is_running_tool(&self, tool_call_id: &str) -> bool {
        self.active_turn
            .as_ref()
            .is_some_and(|turn| turn.tools.contains_key(tool_call_id))
    }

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
        .or_launch_unavailable()?;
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
            .text("id")
            .filter(|id| !id.is_empty() && id.len() <= 512)
            .or_frame()?;
        crate::decode::validate_opaque_text(id, 512).or_frame()?;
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
        let title = value.text("title").unwrap_or("");
        let body = value.text("placeholder").unwrap_or("");
        if value.text("method") != Some("input") {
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
            let unasked = bridge.runs_unasked(&request);
            if bridge.pending.is_some() || (!unasked && self.deny.is_some()) {
                return refused(Refusal::Busy);
            }
            let Some(turn) = self
                .active_turn
                .as_ref()
                .filter(|turn| turn.tools.contains_key(&request.tool_call_id))
            else {
                return refused(Refusal::Unsupported);
            };
            bridge.used.retain(|id| turn.tools.contains_key(id));
            let approved = || {
                let approved = reply(id, "approved", EgressToken::protocol_notification())?;
                AdapterBatch::new(Vec::new(), vec![approved])
            };
            if bridge.mode == SessionAccessMode::FullAccess
                && request.version == 1
                && !request.is_edit()
            {
                bridge.used.insert(request.tool_call_id);
                return approved();
            }
            let same_request = bridge.standing_offer(&request);
            let prepared = match files::prepare(&bridge.workspace, request) {
                Ok(prepared) => prepared,
                Err(refusal) => return refused(refusal),
            };
            if !unasked && !bridge.can_ask() {
                return refused(Refusal::WriteLimit);
            }
            bridge.used.insert(prepared.tool_id().to_owned());
            if unasked && !matches!(prepared, files::Prepared::Edit(_)) {
                return approved();
            }
            bridge.pending = Some(Pending {
                request_id: id.into(),
                prepared,
                approved: unasked,
                written: unasked,
                same_request,
            });
            if unasked {
                return approved();
            }
            self.translator.remember_pending_ui(PendingUiRequest {
                id: id.into(),
                method: BRIDGE_WRITE_METHOD.into(),
                form: None,
                received_at: std::time::Instant::now(),
                timeout_ms: None,
                digest: request_payload_digest(frame).or_frame()?,
            });
            let event =
                self.permission_event(id.into(), request_payload_digest(frame).or_frame()?)?;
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
            .or_frame()?;
        let resource =
            sage_acp_protocol::intent::SafeResourceRef::new(root_id, edit.relative.clone())
                .or_frame()?;
        let admission = admit_pair(&edit.old, &edit.new);
        if let Err(refusal) = write::commit(&bridge.workspace, &edit) {
            return refused(refusal);
        }
        let external = ExternalId::new("piFileId", format!("file-{}", edit.tool_id)).or_frame()?;
        let (additions, deletions) = sage_acp_protocol::intent::line_delta(&edit.old, &edit.new);
        let verb = if edit.created { "Created" } else { "Edited" };
        let facts = FileChangeFacts {
            resource: SafeResourceLocation::Resource { resource },
            summary: SafeText::new("fileSummary", format!("{verb} {}", edit.relative))
                .or_frame()?,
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
}

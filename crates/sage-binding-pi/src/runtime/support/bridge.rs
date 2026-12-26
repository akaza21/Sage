use super::{
    super::{DenyStage, PiRuntime},
    dialog::ui_response,
};
use crate::{
    bridge::{Bridge, Pending, Refusal, files, write},
    translator::PendingUiRequest,
};
use sage_acp_core::{
    AdapterBatch, AdapterEgress, AdapterEvent, AdapterRuntimeError, EgressToken, Frame,
    MessageFields, OrAdapterError, request_payload_digest,
};
use sage_acp_protocol::{
    access_mode::SessionAccessMode,
    contract::{SafeText, SageRootId},
    file_diff::{PairAdmission, admit_pair},
    intent::{
        ExternalId, FileChangeFacts, FileChangeOperation, NormalizedPayload, SafeResourceLocation,
        SafeResourceRef, line_delta,
    },
    lifecycle::{ItemLifecycle, ServerRequestState},
};
use serde_json::{Value, json};

pub(super) fn reply(
    id: &str,
    value: &str,
    token: EgressToken,
) -> Result<AdapterEgress, AdapterRuntimeError> {
    Ok(AdapterEgress::new(ui_response(id, "value", value)?, token))
}

fn answer(id: &str, value: &str) -> Result<AdapterBatch, AdapterRuntimeError> {
    let reply = reply(id, value, EgressToken::protocol_notification())?;
    AdapterBatch::new(Vec::new(), vec![reply])
}

pub(super) fn refused_reply(id: &str, message: &str) -> Result<AdapterBatch, AdapterRuntimeError> {
    let refusal = json!({ "ok": false, "error": message });
    answer(id, &refusal.to_string()).or_frame()
}

enum Stop {
    Refused(Refusal),
    Failed(AdapterRuntimeError),
}

impl From<Refusal> for Stop {
    fn from(refusal: Refusal) -> Self {
        Self::Refused(refusal)
    }
}

impl From<AdapterRuntimeError> for Stop {
    fn from(error: AdapterRuntimeError) -> Self {
        Self::Failed(error)
    }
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
        let id = value.text("id").or_frame()?;
        crate::decode::validate_opaque_text(id, 512).or_frame()?;
        match self.answer_bridge(id, value, frame) {
            Ok(batch) => Ok(batch),
            Err(Stop::Refused(refusal)) => answer(id, refusal.message()),
            Err(Stop::Failed(error)) => Err(error),
        }
    }

    fn answer_bridge(
        &mut self,
        id: &str,
        value: &Value,
        frame: &Frame,
    ) -> Result<AdapterBatch, Stop> {
        if value.text("method") != Some("input") {
            return Err(Refusal::Unsupported.into());
        }
        if self.active_turn.is_none() || self.poisoned {
            return Err(Refusal::Inactive.into());
        }
        let body = value.text("placeholder").unwrap_or("");
        match value.text("title").unwrap_or("") {
            "sage.pi.artifact.v1" => Ok(self.ingest_artifact_bridge(id, body)?),
            "sage.pi.agents.v1" => Ok(self.ingest_agents_bridge(id, body)?),
            _ if self.bridge.is_none() => Err(Refusal::Unsupported.into()),
            "sage.pi.prepare.v1" => self.prepare_tool(id, body, frame),
            "sage.pi.withdraw.v1" => Ok(self.withdraw_bridge_edit(id, body)?),
            "sage.pi.commit.v1" => self.commit_edit(id, body),
            _ => Err(Refusal::Unsupported.into()),
        }
    }

    fn prepare_tool(&mut self, id: &str, body: &str, frame: &Frame) -> Result<AdapterBatch, Stop> {
        if body.len() > files::MAX_BYTES {
            return Err(Refusal::TooLarge.into());
        }
        let request: files::Request =
            serde_json::from_str(body).map_err(|_| Refusal::Unsupported)?;
        let bridge = self.bridge.as_mut().ok_or(Refusal::Unsupported)?;
        if bridge.mode == SessionAccessMode::ReadOnly
            && (!request.is_extension() || request.tool == "powershell")
        {
            return Err(Refusal::ReadOnly.into());
        }
        if bridge.used.contains(&request.tool_call_id) {
            return Err(Refusal::Replayed.into());
        }
        let unasked = bridge.runs_unasked(&request);
        if bridge.pending.is_some() || (!unasked && self.deny.is_some()) {
            return Err(Refusal::Busy.into());
        }
        let turn = self.active_turn.as_ref();
        let turn = turn
            .filter(|turn| turn.tools.contains_key(&request.tool_call_id))
            .ok_or(Refusal::Unsupported)?;
        bridge.used.retain(|id| turn.tools.contains_key(id));
        if bridge.mode == SessionAccessMode::FullAccess
            && request.version == 1
            && !request.is_edit()
        {
            bridge.used.insert(request.tool_call_id);
            return Ok(answer(id, "approved")?);
        }
        let same_request = bridge.standing_offer(&request);
        let prepared = files::prepare(&bridge.workspace, request)?;
        if !unasked && !bridge.can_ask() {
            return Err(Refusal::WriteLimit.into());
        }
        bridge.used.insert(prepared.tool_id().to_owned());
        if !unasked || matches!(prepared, files::Prepared::Edit(_)) {
            bridge.pending = Some(Pending {
                request_id: id.into(),
                prepared,
                approved: unasked,
                written: unasked,
                same_request,
            });
        }
        if unasked {
            return Ok(answer(id, "approved")?);
        }
        let digest = request_payload_digest(frame).or_frame()?;
        self.translator.remember_pending_ui(PendingUiRequest {
            id: id.into(),
            form: None,
            received_at: std::time::Instant::now(),
            timeout_ms: None,
            digest,
        });
        let event = self.permission_event(id.into(), digest)?;
        if let AdapterEvent::PermissionRequest { payload, .. } = &event
            && !sage_acp_core::permission_payload_fits(payload)
        {
            self.discard_bridge_edit();
            self.translator.take_pending_ui();
            self.deny = None;
            return Err(Refusal::TooLarge.into());
        }
        let events = self.gated_tool_item()?.into_iter().chain([event]);
        Ok(AdapterBatch::new(events.collect(), Vec::new())?)
    }

    fn commit_edit(&mut self, id: &str, tool_id: &str) -> Result<AdapterBatch, Stop> {
        let running = self.is_running_tool(tool_id);
        let bridge = self.bridge.as_mut().ok_or(Refusal::Unsupported)?;
        if bridge.mode == SessionAccessMode::ReadOnly {
            return Err(Refusal::ReadOnly.into());
        }
        let pending = bridge.pending.take().ok_or(Refusal::NotApproved)?;
        let files::Prepared::Edit(edit) = pending.prepared else {
            return Err(Refusal::NotApproved.into());
        };
        if !pending.approved || !pending.written || edit.tool_id != tool_id {
            return Err(Refusal::NotApproved.into());
        }
        if !running {
            return Err(Refusal::Inactive.into());
        }
        let root_id = SageRootId::parse(bridge.workspace.root_id()).or_frame()?;
        let resource = SafeResourceRef::new(root_id, edit.relative.clone()).or_frame()?;
        let admission = admit_pair(&edit.old, &edit.new);
        write::commit(&bridge.workspace, &edit)?;
        let external = ExternalId::new("piFileId", format!("file-{tool_id}")).or_frame()?;
        let (additions, deletions) = line_delta(&edit.old, &edit.new);
        let (verb, operation) = if edit.created {
            ("Created", FileChangeOperation::Created)
        } else {
            ("Edited", FileChangeOperation::Updated)
        };
        let facts = FileChangeFacts {
            resource: SafeResourceLocation::Resource { resource },
            summary: SafeText::new("fileSummary", format!("{verb} {}", edit.relative))
                .or_frame()?,
            additions: Some(additions),
            deletions: Some(deletions),
            operation,
        };
        let (payload, admitted) = match admission {
            PairAdmission::Admitted {
                old_bytes,
                new_bytes,
                digest,
            } => {
                let bytes = (old_bytes as u64, new_bytes as u64);
                (
                    NormalizedPayload::file_admitted(facts, 0, bytes, digest),
                    true,
                )
            }
            PairAdmission::SummaryOnly => {
                (NormalizedPayload::file_summary_only(facts, true), false)
            }
        };
        let mut events =
            vec![self.item(external.clone(), ItemLifecycle::Completed, None, payload)?];
        if admitted {
            events.push(AdapterEvent::FilePair {
                id: self.item_identity(external.clone())?,
                external_item_id: external,
                old_text: edit.old,
                new_text: edit.new,
            });
        }
        let written = reply(id, "written", EgressToken::protocol_notification())?;
        Ok(AdapterBatch::new(events, vec![written])?)
    }

    fn withdraw_bridge_edit(
        &mut self,
        id: &str,
        tool_id: &str,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        let bridge = self.bridge.as_ref().or_operation()?;
        if bridge.approved_tool.as_deref() == Some(tool_id) {
            return answer(id, "approved");
        }
        let pending = bridge.pending.as_ref();
        let Some(pending) = pending.filter(|pending| pending.prepared.tool_id() == tool_id) else {
            return answer(id, Refusal::Unsupported.message());
        };
        if pending.approved {
            return answer(id, "approved");
        }
        let request_id = pending.request_id.clone();
        if !self.translator.permission_waiting_for(&request_id) {
            return answer(id, Refusal::Denied.message());
        }
        self.discard_bridge_edit();
        self.translator.take_pending_ui();
        self.deny.take_if(|deny| {
            deny.request_id.as_str() == request_id && deny.stage == DenyStage::Prepared
        });
        let withdrawn = ui_response(id, "value", Refusal::Withdrawn.message())?;
        let response = self.cancel_dialog_response(request_id.clone(), withdrawn)?;
        self.questions.settle(&request_id);
        let resolved = AdapterEvent::PermissionResolved {
            turn_id: self.turn_identity()?,
            external_request_id: super::identity::external("piPermissionId", request_id)?,
            state: ServerRequestState::Cancelled,
        };
        AdapterBatch::new(vec![resolved], vec![response])
    }
}

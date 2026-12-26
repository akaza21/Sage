use serde_json::Value;

use sage_acp_core::{
    AdapterBatch, AdapterEgress, AdapterEvent, AdapterRuntimeError, ELICITATION_CREATE,
    EgressResolution, EgressToken, Elicitation, HarnessReplyKind, MessageFields, OrAdapterError,
    accepted, admit, refused,
};
use sage_acp_protocol::{
    intent::{ExternalId, user_input::UserInputRequest},
    permissions::PermissionDecision,
};

use super::{
    StandardAcpRuntime, answer, permission_identity, scoped_permission_id, sending, telling,
};

const MAX_ELICITATIONS: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reply {
    Pending,
    Accepted,
    Declined,
    Cancelled,
}

pub(super) struct ElicitationIntent {
    wire_id: Value,
    request_digest: [u8; 32],
    form: Box<UserInputRequest>,
    tool_id: Option<String>,
    reply: Reply,
    written: bool,
    turn_request_id: u64,
}

impl ElicitationIntent {
    pub(super) fn admits_tool_completion(
        &self,
        tool_id: &str,
        turn_request_id: Option<u64>,
    ) -> bool {
        self.written
            && self.reply == Reply::Accepted
            && Some(self.turn_request_id) == turn_request_id
            && self.tool_id.as_deref() == Some(tool_id)
    }

    pub(super) fn bound_to_tool(&self, tool_id: &str) -> bool {
        self.tool_id.as_deref() == Some(tool_id)
    }

    pub(super) fn resolve(
        &mut self,
        request_id: &str,
        decision: &PermissionDecision,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        if self.reply != Reply::Pending {
            return Err(AdapterRuntimeError::LaterPermissionMiss);
        }
        match decision {
            PermissionDecision::Answer(answers) if self.form.admit(answers).is_ok() => {
                let result = accepted(&self.form, answers);
                self.reply_with(request_id, Reply::Accepted, result)
            }
            PermissionDecision::Deny(_) => {
                self.reply_with(request_id, Reply::Declined, refused(true))
            }
            PermissionDecision::Ask => Err(AdapterRuntimeError::Operation),
            _ => Err(AdapterRuntimeError::UnsupportedCommand),
        }
    }

    pub(super) fn cancel(
        &mut self,
        request_id: &str,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        if self.reply != Reply::Pending {
            return Err(AdapterRuntimeError::PermissionIntent);
        }
        self.reply_with(request_id, Reply::Cancelled, refused(false))
    }

    pub(super) fn settle(
        &mut self,
        resolution: Option<EgressResolution>,
    ) -> Result<(), AdapterRuntimeError> {
        if self.reply == Reply::Pending {
            return Err(AdapterRuntimeError::EgressIntent);
        }
        match resolution {
            None | Some(EgressResolution::Queued) => {}
            Some(EgressResolution::Written) => self.written = true,
            Some(_) => return Err(AdapterRuntimeError::MandatoryDenyTeardown),
        }
        Ok(())
    }

    fn reply_with(
        &mut self,
        request_id: &str,
        reply: Reply,
        result: Value,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        let external =
            ExternalId::new("permissionRequest", request_id).or_later_permission_miss()?;
        let token = match reply {
            Reply::Accepted => EgressToken::permission_allow(external),
            Reply::Declined => EgressToken::mandatory_deny(external, false),
            Reply::Cancelled | Reply::Pending => EgressToken::permission_cancel(external),
        };
        let egress = answer(&self.wire_id, Ok(result), token)?;
        self.reply = reply;
        Ok(egress)
    }
}

impl StandardAcpRuntime {
    pub(super) fn is_elicitation(&self, value: &Value) -> bool {
        self.profile.elicitation && value.text("method") == Some(ELICITATION_CREATE)
    }

    pub(super) fn ingest_elicitation(
        &mut self,
        value: Value,
        request_digest: [u8; 32],
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        let (wire_token, _, wire_id) = permission_identity(value.get("id"))?;
        let request_id = scoped_permission_id(&self.session_id, self.runtime_epoch, &wire_token)?;
        if let Some(existing) = self.elicitations.get(request_id.as_str()) {
            if existing.request_digest != request_digest {
                return Err(AdapterRuntimeError::Frame);
            }
            return telling(AdapterEvent::IgnoredDuplicate);
        }
        let turn = self
            .turn()
            .map(|turn| turn.request_id)
            .filter(|_| !self.close_pending && !self.safety_alerted);
        let params = value.get("params").cloned().unwrap_or(Value::Null);
        let admitted = admit(
            &params,
            self.active
                .as_ref()
                .map_or("", |active| active.external_id.as_str()),
            turn.is_some(),
        );
        let (payload, form) = match admitted {
            Elicitation::Reply(result) => return reply_now(&wire_id, result),
            Elicitation::Ask { payload, form } => (payload, form),
        };
        if self.elicitations.len() >= MAX_ELICITATIONS {
            let retired = self
                .elicitations
                .iter()
                .find(|(_, intent)| intent.written)
                .map(|(key, _)| key.clone());
            let Some(key) = retired else {
                return reply_now(&wire_id, refused(false));
            };
            self.elicitations.remove(&key);
        }
        let drained = self.active.as_mut().map(|active| active.coalescer.drain());
        let mut events = self.translate_events(drained.unwrap_or_default())?;
        events.push(AdapterEvent::PermissionRequest {
            turn_id: self.turn_identity()?,
            item_id: self.item_identity(request_id.clone())?,
            external_request_id: request_id.clone(),
            payload: *payload,
            request_payload_digest: request_digest,
        });
        let tool_id = params
            .text("toolCallId")
            .filter(|id| !id.is_empty() && id.len() <= 512)
            .map(str::to_owned);
        self.elicitations.insert(
            request_id.as_str().to_owned(),
            ElicitationIntent {
                wire_id,
                request_digest,
                form,
                tool_id,
                reply: Reply::Pending,
                written: false,
                turn_request_id: turn.unwrap_or(0),
            },
        );
        self.held.split_batch(events, Vec::new())
    }

    pub(super) fn retire_turn_elicitations(&mut self, turn_request_id: u64) {
        self.elicitations.retain(|_, intent| {
            !(intent.turn_request_id == turn_request_id && intent.reply == Reply::Pending)
        });
    }
}

fn reply_now(wire_id: &Value, result: Value) -> Result<AdapterBatch, AdapterRuntimeError> {
    let token = EgressToken::harness_reply(HarnessReplyKind::Elicitation);
    sending(answer(wire_id, Ok(result), token)?)
}

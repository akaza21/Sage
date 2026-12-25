use serde_json::json;

use sage_acp_core::{AdapterEgress, AdapterRuntimeError, EgressToken};
use sage_acp_protocol::{contract::SageServerRequestId, permissions::PermissionDecision};

use super::super::{DenyIntent, DenyStage, PiRuntime};
use super::{bridge_answer::session_scope, identity::external};
use crate::bridge::files::{Edit, Prepared};
use crate::translator::ANSWER_ID;
use sage_acp_core::AdapterEvent;
use sage_acp_core::{push_pending_change, question_payload};
use sage_acp_protocol::{
    contract::{BoundedVec, SafeText},
    intent::{NormalizedPayload, PermissionOptionKind, ToolCategory},
};

impl PiRuntime {
    pub(in crate::runtime) fn resolve_later_permission(
        &mut self,
        request_id: &SageServerRequestId,
        decision: PermissionDecision,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        if let Some(reply) = self.bridge_permission(request_id, &decision)? {
            self.questions.reply_pending = true;
            self.questions.settling = Some(request_id.as_str().to_owned());
            return Ok(reply);
        }
        let pending = self
            .deny
            .as_ref()
            .is_some_and(|intent| intent.request_id.as_str() == request_id.as_str());
        if !pending || !self.translator.permission_waiting_for(request_id.as_str()) {
            return Err(AdapterRuntimeError::LaterPermissionMiss);
        }
        if let Some(reply) = self.answer_question(&decision)? {
            self.questions.reply_pending = true;
            self.questions.visible = None;
            self.questions.settling = Some(request_id.as_str().to_owned());
            return sage_acp_core::resolve_later_permission(request_id, &decision, Some(reply))
                .map_err(|_| AdapterRuntimeError::LaterPermissionMiss)?
                .ok_or(AdapterRuntimeError::LaterPermissionMiss);
        }
        let reply = match decision {
            PermissionDecision::Ask => {
                let _ = sage_acp_core::resolve_later_permission(request_id, &decision, None)
                    .map_err(|_| AdapterRuntimeError::LaterPermissionMiss)?;
                return Err(AdapterRuntimeError::Operation);
            }
            PermissionDecision::AllowOnce => {
                let pending = self
                    .translator
                    .take_pending_ui()
                    .ok_or(AdapterRuntimeError::LaterPermissionMiss)?;
                let body = match pending.method.as_str() {
                    "confirm" => serde_json::json!({
                        "type": "extension_ui_response",
                        "id": pending.id,
                        "confirmed": true,
                    }),
                    _ => {
                        self.translator.remember_pending_ui(pending);
                        return Err(AdapterRuntimeError::LaterPermissionMiss);
                    }
                };
                let bytes = serde_json::to_vec(&body).map_err(|_| AdapterRuntimeError::Frame)?;
                let frame = sage_acp_core::OutboundFrame::new(bytes)
                    .map_err(|_| AdapterRuntimeError::Frame)?;
                AdapterEgress::new(frame, EgressToken::protocol_notification())
            }
            PermissionDecision::AllowAlways(_) | PermissionDecision::Answer(_) => {
                return Err(AdapterRuntimeError::UnsupportedCommand);
            }
            PermissionDecision::Deny(_)
                if self
                    .translator
                    .pending_ui()
                    .is_some_and(|p| p.method == "confirm") =>
            {
                let pending = self
                    .translator
                    .take_pending_ui()
                    .ok_or(AdapterRuntimeError::LaterPermissionMiss)?;
                let frame = sage_acp_core::OutboundFrame::new(
                    serde_json::to_vec(
                        &json!({"type":"extension_ui_response","id":pending.id,"cancelled":true}),
                    )
                    .map_err(|_| AdapterRuntimeError::Frame)?,
                )
                .map_err(|_| AdapterRuntimeError::Frame)?;
                AdapterEgress::new(frame, EgressToken::protocol_notification())
            }
            PermissionDecision::Deny(_) => self
                .mandatory_abort()?
                .ok_or(AdapterRuntimeError::Operation)?,
        };
        self.questions.reply_pending = true;
        self.questions.visible = None;
        self.questions.settling = Some(request_id.as_str().to_owned());
        sage_acp_core::resolve_later_permission(request_id, &decision, Some(reply))
            .map_err(|_| AdapterRuntimeError::LaterPermissionMiss)?
            .ok_or(AdapterRuntimeError::LaterPermissionMiss)
    }
}

impl PiRuntime {
    fn answer_question(
        &mut self,
        decision: &PermissionDecision,
    ) -> Result<Option<AdapterEgress>, AdapterRuntimeError> {
        let Some(pending) = self.translator.take_pending_ui() else {
            return Ok(None);
        };
        let Some(form) = pending
            .form
            .as_deref()
            .filter(|form| !form.is_confirmation())
        else {
            self.translator.remember_pending_ui(pending);
            return Ok(None);
        };
        let body = match decision {
            PermissionDecision::Answer(answers) => {
                if form.admit(answers).is_err() {
                    self.translator.remember_pending_ui(pending);
                    return Err(AdapterRuntimeError::UnsupportedCommand);
                }
                let mut content = form.content(answers);
                let Some(value) = content.remove(ANSWER_ID) else {
                    self.translator.remember_pending_ui(pending);
                    return Err(AdapterRuntimeError::UnsupportedCommand);
                };
                json!({"type": "extension_ui_response", "id": pending.id, "value": value})
            }
            PermissionDecision::Deny(_) => {
                json!({"type": "extension_ui_response", "id": pending.id, "cancelled": true})
            }
            PermissionDecision::Ask
            | PermissionDecision::AllowOnce
            | PermissionDecision::AllowAlways(_) => {
                self.translator.remember_pending_ui(pending);
                return Err(AdapterRuntimeError::UnsupportedCommand);
            }
        };
        let bytes = serde_json::to_vec(&body).map_err(|_| AdapterRuntimeError::Frame)?;
        let frame =
            sage_acp_core::OutboundFrame::new(bytes).map_err(|_| AdapterRuntimeError::Frame)?;
        Ok(Some(AdapterEgress::new(
            frame,
            EgressToken::protocol_notification(),
        )))
    }

    pub(super) fn permission_event(
        &mut self,
        external_id: String,
        request_digest: [u8; 32],
    ) -> Result<AdapterEvent, AdapterRuntimeError> {
        let id = external("piPermissionId", external_id)?;
        let pending = self
            .translator
            .pending_ui()
            .filter(|pending| pending.id == id.as_str())
            .ok_or(AdapterRuntimeError::Operation)?;
        let mut offered = pending.offered_option_kinds();
        let confirmation = pending
            .form
            .as_ref()
            .is_some_and(|form| form.is_confirmation());
        if pending.form.is_some() {
            self.questions.visible = Some(pending.id.clone());
        }
        let question = pending
            .form
            .as_deref()
            .map(|form| {
                let mut form = form.clone();
                form.auto_resolution_ms = pending.remaining_ms(self.translator.question_now());
                question_payload("Answer the Pi extension's question", None, form)
                    .map(|mut payload| {
                        if confirmation
                            && let NormalizedPayload::PermissionRequest {
                                offered_option_kinds,
                                ..
                            } = &mut payload
                        {
                            *offered_option_kinds = Some(
                                BoundedVec::new("permissionOptionKinds", offered.clone())
                                    .expect("two approval options"),
                            );
                        }
                        payload
                    })
                    .ok_or(AdapterRuntimeError::Frame)
            })
            .transpose()?;
        let always_allow_scopes = self
            .bridge
            .as_ref()
            .and_then(|bridge| bridge.pending.as_ref())
            .filter(|pending| question.is_none() && pending.same_request.is_some())
            .map(|pending| session_scope(&pending.prepared))
            .transpose()?;
        if always_allow_scopes.is_some() {
            offered.insert(1, PermissionOptionKind::AllowAlways);
        }
        let turn_id = self.turn_identity()?;
        let item_id = self.identity(
            id.clone(),
            Some(turn_id.external_id.clone()),
            turn_id.turn_client_message_id.clone(),
        );
        self.deny = Some(DenyIntent {
            request_id: id.clone(),
            command_id: String::new(),
            stage: DenyStage::Prepared,
            releases: question.is_some(),
        });
        Ok(AdapterEvent::PermissionRequest {
            turn_id,
            item_id,
            external_request_id: id,
            payload: match question {
                Some(question) => question,
                None => NormalizedPayload::PermissionRequest {
                    user_input: None,
                    category: match self
                        .bridge
                        .as_ref()
                        .and_then(|b| b.pending.as_ref())
                        .map(|p| &p.prepared)
                    {
                        Some(Prepared::Edit(_)) => ToolCategory::Edit,
                        Some(Prepared::Shell(_)) => ToolCategory::Execute,
                        Some(Prepared::Extension(ext)) => match self
                            .active_turn
                            .as_ref()
                            .and_then(|turn| turn.tools.get(&ext.tool_id))
                        {
                            Some(NormalizedPayload::ToolCall {
                                category: ToolCategory::Mcp,
                                ..
                            }) => ToolCategory::Mcp,
                            _ => ToolCategory::Extension,
                        },
                        None => ToolCategory::Other,
                    },

                    summary: SafeText::new(
                        "permissionSummary",
                        match self
                            .bridge
                            .as_ref()
                            .and_then(|b| b.pending.as_ref())
                            .map(|p| &p.prepared)
                        {
                            Some(Prepared::Edit(edit)) => {
                                let verb = match edit {
                                    Edit { created: true, .. } => "create",
                                    Edit { replaces: true, .. } => "edit",
                                    _ => "overwrite",
                                };
                                let mut text = format!("Allow Pi to {verb} {}?", edit.relative);
                                push_pending_change(
                                    &mut text,
                                    &edit.relative,
                                    &edit.old,
                                    &edit.new,
                                );
                                text
                            }
                            Some(Prepared::Shell(shell)) => {
                                format!("Allow Pi to run this command?\n{}", shell.shown)
                            }
                            Some(Prepared::Extension(extension)) => {
                                extension.summary.as_str().to_owned()
                            }
                            None => "Pi extension gate is awaiting your decision".into(),
                        },
                    )
                    .map_err(|_| AdapterRuntimeError::Frame)?,
                    always_allow_scopes: BoundedVec::new(
                        "alwaysAllowScopes",
                        always_allow_scopes.into_iter().collect(),
                    )
                    .map_err(|_| AdapterRuntimeError::Frame)?,
                    accepts_deny_reason: self
                        .bridge
                        .as_ref()
                        .is_some_and(|bridge| bridge.pending.is_some()),
                    offered_option_kinds: Some(
                        BoundedVec::new("permissionOptionKinds", offered)
                            .map_err(|_| AdapterRuntimeError::Frame)?,
                    ),
                    reason: None,
                    is_plan_approval: false,
                },
            },
            request_payload_digest: request_digest,
        })
    }
}

use serde_json::Value;

use super::{
    super::{DenyIntent, PiRuntime},
    bridge_answer::session_scope,
    dialog::ui_response,
    identity::external,
};
use crate::bridge::{
    Pending,
    files::{Edit, Prepared},
};
use crate::translator::{ANSWER_ID, PendingUiRequest};
use sage_acp_core::{
    AdapterEgress, AdapterEvent, AdapterRuntimeError, EgressToken, OrAdapterError,
    push_pending_change, question_payload,
};
use sage_acp_protocol::{
    contract::{BoundedVec, SafeText, SageServerRequestId},
    intent::{NormalizedPayload, PermissionOptionKind, ToolCategory},
    permissions::PermissionDecision,
};

impl PiRuntime {
    pub(in crate::runtime) fn resolve_later_permission(
        &mut self,
        request_id: &SageServerRequestId,
        decision: PermissionDecision,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        let id = request_id.as_str();
        let reply = match self.bridge_permission(request_id, &decision)? {
            Some(reply) => reply,
            None => {
                let denied = self.deny.as_ref();
                let pending = self
                    .translator
                    .pending_ui()
                    .filter(|pending| pending.id == id)
                    .filter(|_| denied.is_some_and(|deny| deny.request_id.as_str() == id))
                    .or_later_permission_miss()?;
                let reply = match dialog_answer(pending, &decision)? {
                    Some((key, value)) => {
                        let frame = ui_response(id, key, value)?;
                        self.translator.take_pending_ui();
                        AdapterEgress::new(frame, EgressToken::protocol_notification())
                    }
                    None => self.mandatory_abort()?.or_operation()?,
                };
                sage_acp_core::resolve_later_permission(request_id, &decision, Some(reply))
                    .or_later_permission_miss()?
                    .or_later_permission_miss()?
            }
        };
        self.questions.settle(id);
        Ok(reply)
    }

    pub(super) fn permission_event(
        &mut self,
        external_id: String,
        request_payload_digest: [u8; 32],
    ) -> Result<AdapterEvent, AdapterRuntimeError> {
        let id = external("piPermissionId", external_id)?;
        let pending = self
            .translator
            .pending_ui()
            .filter(|pending| pending.id == id.as_str())
            .or_operation()?;
        let asks = pending.form.is_some();
        let payload = match pending.form.as_deref() {
            Some(form) => {
                let mut form = form.clone();
                let confirmation = form.is_confirmation();
                form.auto_resolution_ms = pending.remaining_ms(self.translator.question_now());
                self.questions.visible = Some(pending.id.clone());
                let mut payload =
                    question_payload("Answer the Pi extension's question", None, form)
                        .or_frame()?;
                if confirmation
                    && let NormalizedPayload::PermissionRequest {
                        offered_option_kinds,
                        ..
                    } = &mut payload
                {
                    *offered_option_kinds = Some(offered(false)?);
                }
                payload
            }
            None => self.gate_payload()?,
        };
        self.deny = Some(DenyIntent::new(id.clone(), asks));
        Ok(AdapterEvent::PermissionRequest {
            turn_id: self.turn_identity()?,
            item_id: self.item_identity(id.clone())?,
            external_request_id: id,
            payload,
            request_payload_digest,
        })
    }

    fn gate_payload(&self) -> Result<NormalizedPayload, AdapterRuntimeError> {
        let Pending {
            prepared,
            same_request,
            ..
        } = (self.bridge.as_ref())
            .and_then(|bridge| bridge.pending.as_ref())
            .or_operation()?;
        let (category, summary) = match prepared {
            Prepared::Edit(edit) => {
                let verb = match edit {
                    Edit { created: true, .. } => "create",
                    Edit { replaces: true, .. } => "edit",
                    _ => "overwrite",
                };
                let mut text = format!("Allow Pi to {verb} {}?", edit.relative);
                push_pending_change(&mut text, &edit.relative, &edit.old, &edit.new);
                (ToolCategory::Edit, text)
            }
            Prepared::Shell(shell) => (
                ToolCategory::Execute,
                format!("Allow Pi to run this command?\n{}", shell.shown),
            ),
            Prepared::Extension(extension) => {
                let tool = self
                    .active_turn
                    .as_ref()
                    .and_then(|turn| turn.tools.get(&extension.tool_id));
                let category = match tool {
                    Some(NormalizedPayload::ToolCall {
                        category: ToolCategory::Mcp,
                        ..
                    }) => ToolCategory::Mcp,
                    _ => ToolCategory::Extension,
                };
                (category, extension.summary.as_str().to_owned())
            }
        };
        let scope = same_request.map(|_| session_scope(prepared)).transpose()?;
        Ok(NormalizedPayload::PermissionRequest {
            user_input: None,
            category,
            summary: SafeText::new("permissionSummary", summary).or_frame()?,
            offered_option_kinds: Some(offered(scope.is_some())?),
            always_allow_scopes: BoundedVec::new("alwaysAllowScopes", scope.into_iter().collect())
                .or_frame()?,
            accepts_deny_reason: true,
            reason: None,
            is_plan_approval: false,
        })
    }
}

fn offered<const N: usize>(
    always: bool,
) -> Result<BoundedVec<PermissionOptionKind, N>, AdapterRuntimeError> {
    use PermissionOptionKind::{AllowAlways, AllowOnce, RejectOnce};
    let kinds = if always {
        vec![AllowOnce, AllowAlways, RejectOnce]
    } else {
        vec![AllowOnce, RejectOnce]
    };
    BoundedVec::new("permissionOptionKinds", kinds).or_frame()
}

fn dialog_answer(
    pending: &PendingUiRequest,
    decision: &PermissionDecision,
) -> Result<Option<(&'static str, Value)>, AdapterRuntimeError> {
    let question = (pending.form.as_deref()).filter(|form| !form.is_confirmation());
    match (decision, question) {
        (PermissionDecision::Answer(answers), Some(form)) if form.admit(answers).is_ok() => {
            let value = form.content(answers).remove(ANSWER_ID);
            Ok(Some((
                "value",
                value.ok_or(AdapterRuntimeError::UnsupportedCommand)?,
            )))
        }
        (PermissionDecision::Deny(_), _) if pending.form.is_some() => {
            Ok(Some(("cancelled", true.into())))
        }
        (PermissionDecision::Deny(_), _) => Ok(None),
        (PermissionDecision::AllowOnce, None) if pending.form.is_some() => {
            Ok(Some(("confirmed", true.into())))
        }
        (PermissionDecision::AllowOnce, None) => Err(AdapterRuntimeError::LaterPermissionMiss),
        (PermissionDecision::Ask, None) => Err(AdapterRuntimeError::Operation),
        _ => Err(AdapterRuntimeError::UnsupportedCommand),
    }
}

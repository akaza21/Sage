use serde_json::{Value, json};

use sage_acp_core::{
    AdapterBatch, AdapterEgress, AdapterEvent, AdapterRuntimeError, GoalAction, GoalCommand,
    NativeRpcReply, OrAdapterError, valid_objective,
};
use sage_acp_protocol::contract::RequiredText;

use super::{PendingRequest, StandardAcpRuntime, ingress::with_closing, map_translation};

impl StandardAcpRuntime {
    pub(super) fn steer(
        &mut self,
        prompt: sage_acp_core::Prompt,
        _client_message_id: RequiredText<512>,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        self.require(|offers| offers.active_turn_steer)?;
        if prompt.as_str().trim_start().starts_with('/')
            || prompt.display_text().trim_start().starts_with('/')
            || prompt.command_revision.is_some()
            || prompt.action.is_some()
        {
            return Err(AdapterRuntimeError::UnsupportedCommand);
        }
        if self.close_pending
            || self.safety_alerted
            || self.delivery_unknown.is_some()
            || self
                .pending
                .values()
                .any(|pending| matches!(pending, PendingRequest::Steer))
        {
            return Err(AdapterRuntimeError::Operation);
        }
        let active = self.active.as_ref().or_operation()?;
        if active.turn.is_none() {
            return Err(AdapterRuntimeError::Operation);
        }
        let blocks = sage_acp_core::prompt_blocks(&prompt, self.capabilities.as_ref())
            .map_err(|_| AdapterRuntimeError::UnsupportedCommand)?;
        let params = json!({"sessionId": active.external_id.as_str(), "prompt": blocks});
        self.request(PendingRequest::Steer, "session/prompt", params)
    }

    pub(super) fn steer_response(
        &mut self,
        value: Value,
        request_id: u64,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        let accepted = value.get("error").is_none();
        if accepted && !value.get("result").is_some_and(Value::is_object) {
            return Err(AdapterRuntimeError::Frame);
        }
        let mut events = Vec::new();
        if accepted && let Some(active) = self.active.as_mut() {
            let drained = active.coalescer.drain();
            let closed = active
                .translator
                .advance_message_block()
                .map_err(map_translation)?;
            let ended = with_closing(drained, closed);
            if !ended.is_empty() {
                events.extend(self.translate(ended)?.into_parts().0);
            }
        }
        events.push(AdapterEvent::SteerResponse {
            request_id,
            accepted,
        });
        AdapterBatch::new(events, Vec::new())
    }

    pub(super) fn prepare_goal(
        &mut self,
        action: &GoalAction,
    ) -> Result<bool, AdapterRuntimeError> {
        if !self.profile.capability_ceiling.goal_set {
            return Err(AdapterRuntimeError::UnsupportedCommand);
        }
        let objective = match action {
            GoalAction::Set { objective }
                if valid_objective(objective) && objective.trim() != "clear" =>
            {
                objective.as_str()
            }
            _ => return Err(AdapterRuntimeError::UnsupportedCommand),
        };
        let commands = self
            .active
            .as_ref()
            .ok_or(AdapterRuntimeError::UnsupportedCommand)?
            .commands
            .snapshot();
        if !commands
            .commands
            .iter()
            .any(|command| command.name == "goal")
        {
            return Err(AdapterRuntimeError::UnsupportedCommand);
        }
        self.native_rpc_reply = Some(NativeRpcReply::GoalCommand(GoalCommand {
            revision: commands.revision,
            name: RequiredText::new("goalCommand", "goal").or_operation()?,
            input: RequiredText::new("goalInput", objective).or_operation()?,
        }));
        Ok(true)
    }
}

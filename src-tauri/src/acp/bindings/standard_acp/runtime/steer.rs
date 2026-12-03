//! Mid-turn steering (`AdapterCommand::Steer` -> `session/prompt`) with a
//! strict non-terminal response guard, plus command-backed `/goal` admission
//! (`prepare_goal_command`) for Standard ACP runtimes.

use serde_json::{Value, json};

use crate::acp::{
    bindings::adapter::{
        AdapterBatch, AdapterEgress, AdapterEvent as SharedEvent, AdapterRuntimeError,
    },
    goal::{GoalAction, GoalCommand, NativeRpcReply, valid_objective},
};
use sage_acp_protocol::contract::RequiredText;

use super::{PendingRequest, StandardAcpRuntime};

impl StandardAcpRuntime {
    pub(super) fn steer(
        &mut self,
        prompt: crate::acp::transcript_quote::Prompt,
        _client_message_id: RequiredText<512>,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        if !self
            .capabilities
            .as_ref()
            .is_some_and(|capabilities| capabilities.active_turn_steer)
        {
            return Err(AdapterRuntimeError::UnsupportedCommand);
        }
        // Leading `/` commands must always queue rather than steering mid-turn.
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
        let active = self.active.as_ref().ok_or(AdapterRuntimeError::Operation)?;
        if active.turn.is_none() {
            return Err(AdapterRuntimeError::Operation);
        }
        let blocks =
            crate::acp::attached_context::files::prompt_blocks(&prompt, self.capabilities.as_ref())
                .map_err(|_| AdapterRuntimeError::UnsupportedCommand)?;
        let id = self.next_request_id.saturating_add(1);
        let session_id = active.external_id.clone();
        self.reserve(
            PendingRequest::Steer,
            json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "session/prompt",
                "params": {
                    "sessionId": session_id.as_str(),
                    "prompt": blocks,
                }
            }),
        )
    }

    /// Handles a JSON-RPC response correlated with `PendingRequest::Steer`.
    /// Non-terminal guard: a steer response MUST NEVER emit `TurnTerminal`
    /// and MUST NEVER close the primary turn or its open items.
    pub(super) fn steer_response(
        &mut self,
        value: Value,
        request_id: u64,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        let accepted = if value.get("error").is_some() {
            false
        } else if value.get("result").is_some_and(Value::is_object) {
            true
        } else {
            return Err(AdapterRuntimeError::Frame);
        };
        let mut events = Vec::new();
        if accepted && let Some(active) = self.active.as_mut() {
            let mut pre_steer = active.coalescer.drain();
            let closed = active
                .translator
                .advance_message_block()
                .map_err(super::map_translation)?;
            pre_steer.retain(|ev| {
                let super::super::translator::AdapterEvent::Item { external_key, .. } = ev else {
                    return true;
                };
                !closed.iter().any(|item| {
                    matches!(
                        item,
                        super::super::translator::AdapterEvent::Item {
                            external_key: closed_key,
                            ..
                        } if closed_key == external_key
                    )
                })
            });
            pre_steer.extend(closed);
            if !pre_steer.is_empty() {
                events.extend(self.translate(pre_steer)?.into_parts().0);
            }
        }
        events.push(SharedEvent::SteerResponse {
            request_id,
            accepted,
        });
        AdapterBatch::new(events, Vec::new())
    }

    /// Prepares a command-backed `/goal` turn when the live command catalog
    /// advertises `goal` and the binding ceiling permits it.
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
            name: RequiredText::new("goalCommand", "goal")
                .map_err(|_| AdapterRuntimeError::Operation)?,
            input: RequiredText::new("goalInput", objective)
                .map_err(|_| AdapterRuntimeError::Operation)?,
        }));
        Ok(true)
    }
}

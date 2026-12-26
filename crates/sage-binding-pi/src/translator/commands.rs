use serde_json::Value;

use super::{
    ActiveTurn, PENDING_COMMANDS, PendingRequest, PiTranslator, Request, TurnLifecycle, TurnPhase,
    validate_id,
};
use crate::{
    decode::{FRAME_BYTES, PROMPT_BYTES, validate_opaque_text},
    protocol::{AdapterError, Outbound},
};

impl PiTranslator {
    pub(crate) fn mark_prompt_written(&mut self, command_id: &str) -> Result<(), AdapterError> {
        self.active
            .as_mut()
            .filter(|turn| turn.prompt_command_id == command_id)
            .ok_or(AdapterError::Correlation)?
            .lifecycle
            .written()
    }

    pub(crate) fn reject_before_write(&mut self, command_id: &str) -> Result<(), AdapterError> {
        let pending = self
            .pending
            .get(command_id)
            .ok_or(AdapterError::Correlation)?;
        if pending.request.starts_turn()
            && self.active.as_ref().is_none_or(|turn| {
                turn.prompt_command_id != command_id || turn.lifecycle.phase != TurnPhase::Reserved
            })
        {
            return Err(AdapterError::Correlation);
        }
        if (self.initialization.iter().flatten()).any(|id| id == command_id) {
            self.reset_initialization();
            return Ok(());
        }
        let Some(pending) = self.pending.remove(command_id) else {
            return Ok(());
        };
        if let Some(digest) = pending.claimed_echo {
            self.restore_injected(digest);
        }
        match pending.request {
            Request::Prompt | Request::Compact => self.active = None,
            Request::Abort => {
                if let Some(turn) = self.active.as_mut()
                    && pending.turn_command.as_ref() == Some(&turn.prompt_command_id)
                    && !turn.settled()
                {
                    turn.lifecycle.resolve_abort(false);
                }
            }
            _ => {}
        }
        Ok(())
    }

    pub(crate) fn begin(
        &mut self,
        request: Request,
        fields: Value,
    ) -> Result<Outbound, AdapterError> {
        match &request {
            Request::NewSession | Request::Resume(_) => {
                if !self.pending.is_empty() || self.running().is_some() {
                    return Err(AdapterError::SessionTransitionBusy);
                }
                if let Request::Resume(id) = &request {
                    validate_id("session ID", id)?;
                }
            }
            Request::Steer => return self.begin_steer(fields),
            Request::Abort if self.running().is_none() => return Err(AdapterError::StaleIntent),
            Request::SessionName => {
                let name = fields["name"].as_str().unwrap_or_default();
                validate_opaque_text(name, super::SESSION_NAME_BYTES)
                    .map_err(|_| AdapterError::Limit("session name"))?;
            }
            _ => {}
        }
        let outbound = self.issue(request, fields)?;
        if outbound.request == Request::Abort
            && let Some(turn) = self.active.as_mut()
        {
            turn.lifecycle.request_abort();
        }
        Ok(outbound)
    }

    pub(crate) fn begin_initialize(&mut self) -> Result<[Outbound; 2], AdapterError> {
        if self.initialization.is_some() {
            return Err(AdapterError::InitializationAlreadyActive);
        }
        if self.pending.len() > PENDING_COMMANDS - 2 {
            return Err(AdapterError::CommandCapacity);
        }
        let both = [
            self.issue(Request::State, Value::Null)?,
            self.issue(Request::Models, Value::Null)?,
        ];
        self.initialization = Some(both.each_ref().map(|sent| sent.command_id.clone()));
        Ok(both)
    }

    pub(crate) fn begin_turn(
        &mut self,
        turn_key: String,
        request: Request,
        fields: Value,
        command: bool,
    ) -> Result<Outbound, AdapterError> {
        for text in [&fields["message"], &fields["customInstructions"]] {
            validate_message(text)?;
        }
        if !self.admitted {
            return Err(AdapterError::LaunchNotAdmitted);
        }
        validate_id("Turn key", &turn_key)?;
        if (self.pending.values())
            .any(|pending| matches!(pending.request, Request::NewSession | Request::Resume(_)))
        {
            return Err(AdapterError::SessionTransitionBusy);
        }
        if self.running().is_some() {
            return Err(AdapterError::PromptAlreadyActive);
        }
        let outbound = self.issue(request, fields)?;
        self.active = Some(ActiveTurn {
            extension_messages: 0,
            injected_user_messages: Default::default(),
            turn_key,
            prompt_command_id: outbound.command_id.clone(),
            lifecycle: TurnLifecycle::new(command),
            authority_denied: false,
            tools: sage_acp_core::ToolLedger::new(super::TOOLS_PER_TURN),
            compaction_active: false,
            compaction_failure_shown: false,
            thought_active: false,
            settlement_outcome: super::TerminalOutcome::Completed,
            settlement_message: None,
            retry_attempt: None,
            retry_notices: 0,
            retry_failed: false,
            retry_final_error: None,
            retry_waiting: None,
            unknown_kinds: Default::default(),
            unknown_suppression_emitted: false,
            last_reply: None,
            dropped_frame: false,
            reply_open: false,
        });
        Ok(outbound)
    }

    fn begin_steer(&mut self, fields: Value) -> Result<Outbound, AdapterError> {
        validate_message(&fields["message"])?;
        self.running()
            .filter(|turn| {
                !turn.authority_denied && turn.lifecycle.phase == TurnPhase::ModelRunning
            })
            .ok_or(AdapterError::StaleIntent)?;
        let echo = super::events::injected_digest(fields["message"].as_str().unwrap_or_default());
        let outbound = self.issue(Request::Steer, fields)?;
        let claimed_echo = self.claim_injected(echo);
        if let Some(pending) = self.pending.get_mut(&outbound.command_id) {
            pending.claimed_echo = claimed_echo;
        }
        Ok(outbound)
    }

    fn issue(&mut self, request: Request, mut fields: Value) -> Result<Outbound, AdapterError> {
        if self.pending.len() >= PENDING_COMMANDS {
            return Err(AdapterError::CommandCapacity);
        }
        self.next_command = self
            .next_command
            .checked_add(1)
            .ok_or(AdapterError::CommandCapacity)?;
        let command_id = format!("pi-{}-{}", self.epoch, self.next_command);
        let frame_bytes = if fields.get("images").is_some() {
            sage_core::limits::PROMPT_FRAME_BYTES
        } else {
            FRAME_BYTES
        };
        fields["type"] = request.command().into();
        fields["id"] = command_id.as_str().into();
        let line = fields.to_string();
        if line.len() >= frame_bytes {
            return Err(AdapterError::Limit("outbound frame bytes"));
        }
        let turn_command = match request {
            Request::Prompt | Request::Compact => Some(command_id.clone()),
            Request::Abort | Request::Steer => {
                (self.active.as_ref()).map(|turn| turn.prompt_command_id.clone())
            }
            _ => None,
        };
        let pending = PendingRequest {
            request: request.clone(),
            turn_command,
            claimed_echo: None,
            closed: false,
        };
        self.pending.insert(command_id.clone(), pending);
        Ok(Outbound {
            command_id,
            line,
            request,
        })
    }
}

fn validate_message(message: &Value) -> Result<(), AdapterError> {
    let valid = |text: &str| !text.is_empty() && text.len() <= PROMPT_BYTES && !text.contains('\0');
    message
        .as_str()
        .is_none_or(valid)
        .then_some(())
        .ok_or(AdapterError::Limit("prompt bytes"))
}

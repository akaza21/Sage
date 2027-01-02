use serde_json::Value;

use crate::{NativeCommand, NativeRequest, Operation};
use sage_acp_core::{
    AdapterEgress, AdapterEvent, AdapterRuntimeError, MessageFields, NativeRpcReply, OrAdapterError,
};
use sage_acp_protocol::{
    session_control::SessionControl,
    usage::{SessionSpend, UsageSnapshot},
};

use super::super::{PiRuntime, RequestKind};

impl PiRuntime {
    pub(in crate::runtime) fn begin_native(
        &mut self,
        request: NativeRequest,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        if self.poisoned
            || self.external_session.is_none()
            || self.native_pending.is_some()
            || self.fork.is_some()
        {
            return Err(AdapterRuntimeError::Operation);
        }
        self.native_rpc_reply = None;
        let egress = self.begin_one(Operation::Native(request), RequestKind::Native)?;
        self.native_pending = Some(self.command_id(&egress)?);
        Ok(egress)
    }

    pub(super) fn command_id(&self, egress: &AdapterEgress) -> Result<String, AdapterRuntimeError> {
        egress
            .token()
            .request_id()
            .and_then(|id| self.reservations.get(&id))
            .map(|reservation| reservation.command_id.clone())
            .or_operation()
    }

    pub(in crate::runtime) fn command_prompt(
        &mut self,
        prompt: sage_acp_core::Prompt,
        client_message_id: sage_acp_protocol::contract::RequiredText<512>,
        access_mode: sage_acp_protocol::access_mode::SessionAccessMode,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        self.require_bridge_ready()?;
        if self.external_session.is_none() || self.active_turn.is_some() {
            return Err(AdapterRuntimeError::Operation);
        }
        let external_id =
            sage_acp_protocol::intent::ExternalId::new("piTurnId", client_message_id.as_str())
                .or_operation()?;
        let egress = self.begin_prompt(&prompt, external_id.as_str())?;
        self.commands_discovered = false;
        self.chrome.clear_offer();
        self.active_turn = Some(super::super::TurnIntent::new(
            external_id,
            client_message_id,
        ));
        self.begin_bridge_turn(access_mode);
        Ok(egress)
    }

    pub(in crate::runtime) fn begin_control(
        &mut self,
        control: &SessionControl,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        match control {
            SessionControl::ForkAt { target } => self.begin_fork_at(target.clone()),
            SessionControl::RewindConversation { before } => self.begin_rewind(before.clone()),
            SessionControl::SetTitle { title } => self.begin_native(NativeRequest::SessionName {
                name: title.as_str().to_owned(),
            }),
            SessionControl::StopActivity { activity_id } if self.is_current_retry(activity_id) => {
                self.begin_native(NativeRequest::AbortRetry)
            }
            SessionControl::UndoTurn { .. }
            | SessionControl::RewindFiles { .. }
            | SessionControl::StopActivity { .. }
            | SessionControl::ReadMcpServers
            | SessionControl::ReloadMcpServers
            | SessionControl::SignInMcpServer { .. }
            | SessionControl::ReconnectMcpServer { .. } => {
                Err(AdapterRuntimeError::UnsupportedCommand)
            }
        }
    }

    pub(super) fn native_reply(
        &mut self,
        command_id: &str,
        command: NativeCommand,
        data: Option<Value>,
    ) -> Result<(Option<AdapterEvent>, Option<AdapterEgress>), AdapterRuntimeError> {
        let awaited = self
            .native_pending
            .take_if(|pending| pending == command_id)
            .is_some();
        if self.is_fork_step(command_id) {
            let egress = self.fork_reply(command, data, awaited)?;
            return Ok((Some(AdapterEvent::Absorbed), egress));
        }
        let reply = match (command, data) {
            (NativeCommand::SessionStats, Some(data)) => match session_spend(&data) {
                Some(session) => {
                    self.usage.replace(UsageSnapshot {
                        session: Some(session),
                        ..UsageSnapshot::default()
                    });
                    NativeRpcReply::UsageRead
                }
                None => NativeRpcReply::Rejected,
            },
            (NativeCommand::SessionName, Some(_)) => NativeRpcReply::Controlled(None),

            (NativeCommand::AbortRetry, Some(_)) => NativeRpcReply::Controlled(None),

            (
                NativeCommand::Clone
                | NativeCommand::Fork
                | NativeCommand::ForkMessages
                | NativeCommand::ForkState
                | NativeCommand::ReturnToSession,
                _,
            )
            | (_, None) => NativeRpcReply::Rejected,
        };
        if !awaited {
            return Ok((Some(AdapterEvent::IgnoredLate), None));
        }
        self.native_rpc_reply = Some(reply);
        Ok((Some(AdapterEvent::Absorbed), None))
    }

    pub(in crate::runtime) fn abandon_native(&mut self) {
        self.native_pending = None;
    }
}

fn session_spend(data: &Value) -> Option<SessionSpend> {
    let tokens = data.get("tokens")?;
    let count = |field: &str| tokens.number(field);
    Some(
        SessionSpend {
            input_tokens: count("input")?,
            output_tokens: count("output")?,
            cache_read_tokens: count("cacheRead")?,
            cache_write_tokens: count("cacheWrite")?,
            total_tokens: count("total")?,
            cost_usd: None,
        }
        .with_cost(data.get("cost").and_then(Value::as_f64)),
    )
}

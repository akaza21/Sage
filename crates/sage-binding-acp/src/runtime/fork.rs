//! Standard ACP `session/fork` and fork-and-rebind rewind state machine.

use serde_json::{Value, json};

use sage_acp_core::{
    AdapterEgress, AdapterRuntimeError, EgressResolution, EgressToken, MessageFields,
    NativeRpcReply, OrAdapterError,
};
use sage_acp_protocol::{intent::ExternalId, session_control::SessionControl};

use super::super::translator::encode_fork_params;
use super::{StandardAcpRuntime, outbound};

const MAX_FORK_RESPONSE_BYTES: usize = 512 * 1024;

pub(super) struct PendingFork {
    pub(super) request_id: u64,
    pub(super) is_rewind: bool,
}

impl StandardAcpRuntime {
    fn supports_fork(&self) -> bool {
        self.capabilities
            .as_ref()
            .is_some_and(|caps| caps.rewind.fork_at)
    }

    fn supports_fork_rebind(&self) -> bool {
        self.capabilities
            .as_ref()
            .is_some_and(|caps| caps.rewind.fork_rebind && caps.rewind.effects.conversation)
    }

    fn fork_busy(&self) -> bool {
        self.delivery_unknown.is_some()
            || self.pending_fork.is_some()
            || self.pending_native_read.is_some()
            || self.close_pending
            || self.pending_prompt.is_some()
            || self
                .active
                .as_ref()
                .is_none_or(|active| active.turn.is_some())
    }

    pub(super) fn fork_session_cmd(&mut self) -> Result<AdapterEgress, AdapterRuntimeError> {
        if !self.supports_fork() {
            return Err(AdapterRuntimeError::UnsupportedCommand);
        }
        self.begin_fork_rpc(None, false)
    }

    pub(super) fn answered_control_cmd(&mut self, control: &SessionControl) -> bool {
        if self.fork_busy() {
            return false;
        }
        match control {
            SessionControl::RewindConversation { before }
                if self.supports_fork_rebind()
                    && before.previous_inclusive_native_turn_id.is_none() =>
            {
                self.native_rpc_reply = Some(NativeRpcReply::Controlled(None));
                true
            }
            SessionControl::ForkAt { target }
                if self.supports_fork() && target.inclusive_native_turn_id.is_none() =>
            {
                self.native_rpc_reply = Some(NativeRpcReply::Rejected);
                true
            }
            _ => false,
        }
    }

    pub(super) fn session_control_cmd(
        &mut self,
        control: &SessionControl,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        match control {
            SessionControl::ForkAt { target } => {
                if !self.supports_fork() {
                    return Err(AdapterRuntimeError::UnsupportedCommand);
                }
                let target_id = target
                    .inclusive_native_turn_id
                    .as_ref()
                    .ok_or(AdapterRuntimeError::UnsupportedCommand)?;
                self.begin_fork_rpc(Some(target_id.as_str()), false)
            }
            SessionControl::RewindConversation { before } => {
                if !self.supports_fork_rebind() {
                    return Err(AdapterRuntimeError::UnsupportedCommand);
                }
                let target_id = before
                    .previous_inclusive_native_turn_id
                    .as_ref()
                    .ok_or(AdapterRuntimeError::Operation)?;
                self.begin_fork_rpc(Some(target_id.as_str()), true)
            }
            _ => Err(AdapterRuntimeError::UnsupportedCommand),
        }
    }

    fn begin_fork_rpc(
        &mut self,
        target: Option<&str>,
        is_rewind: bool,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        if self.fork_busy() {
            return Err(AdapterRuntimeError::Operation);
        }
        let session_id = self.active.as_ref().or_operation()?.external_id.clone();
        let cwd_path = sage_core::win32_path::simplified(&self.workspace_root);
        let cwd = cwd_path.to_str().or_operation()?;
        let id = self
            .next_request_id
            .checked_add(1)
            .filter(|id| *id <= i64::MAX as u64)
            .or_operation()?;
        let params = encode_fork_params(
            session_id.as_str(),
            cwd,
            self.handshake.mcp_servers_value(),
            target,
        );
        let frame = outbound(json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "session/fork",
            "params": params,
        }))?;
        self.next_request_id = id;
        self.native_rpc_reply = None;
        self.pending_fork = Some(PendingFork {
            request_id: id,
            is_rewind,
        });
        Ok(AdapterEgress::new(
            frame,
            EgressToken::native_rpc_continuation(id),
        ))
    }

    fn fork_write(&mut self, id: u64, resolution: EgressResolution) -> bool {
        let Some(pending) = &self.pending_fork else {
            return false;
        };
        if pending.request_id != id {
            return false;
        }
        if resolution.is_undelivered() {
            self.pending_fork = None;
        }
        if resolution == EgressResolution::DeliveryUnknown {
            self.delivery_unknown = Some(id);
        }
        true
    }

    pub(super) fn resolve_egress_cmd(
        &mut self,
        token: EgressToken,
        resolution: EgressResolution,
    ) -> Result<(), AdapterRuntimeError> {
        if let Some(id) = token.request_id()
            && self.fork_write(id, resolution)
        {
            return Ok(());
        }
        self.resolve_egress_inner(token, resolution)
    }

    pub(super) fn accept_oversized_native_rpc(&mut self, id: u64) -> bool {
        if self
            .pending_native_read
            .as_ref()
            .is_some_and(|pending| pending.request_id == id)
        {
            self.pending_native_read = None;
            self.native_rpc_reply = Some(NativeRpcReply::TooLarge);
            return true;
        }
        if self
            .pending_fork
            .as_ref()
            .is_some_and(|pending| pending.request_id == id)
        {
            self.pending_fork = None;
            self.native_rpc_reply = Some(NativeRpcReply::TooLarge);
            return true;
        }
        false
    }

    pub(super) fn try_ingest_native_rpc_response(&mut self, value: &Value, bytes: usize) -> bool {
        self.try_ingest_native_read_response(value, bytes)
            || self.try_ingest_fork_response(value, bytes)
    }

    fn try_ingest_fork_response(&mut self, value: &Value, bytes: usize) -> bool {
        let Some(pending) = &self.pending_fork else {
            return false;
        };
        if value.get("method").is_some() || value.number("id") != Some(pending.request_id) {
            return false;
        }
        let pending = self.pending_fork.take().expect("pending fork");
        let reply = if bytes > MAX_FORK_RESPONSE_BYTES {
            NativeRpcReply::TooLarge
        } else if value.get("error").is_some() {
            NativeRpcReply::Rejected
        } else {
            let new_id = value
                .pointer("/result/sessionId")
                .and_then(Value::as_str)
                .and_then(|id| ExternalId::new("externalSessionId", id).ok())
                .filter(|id| {
                    self.active
                        .as_ref()
                        .is_none_or(|active| &active.external_id != id)
                });
            match new_id {
                Some(id) if pending.is_rewind => NativeRpcReply::RewoundTo(id),
                Some(id) => NativeRpcReply::Forked(id),
                None => NativeRpcReply::Rejected,
            }
        };
        self.native_rpc_reply = Some(reply);
        true
    }

    pub(super) fn take_completed_fork_cursor(&mut self) -> Option<ExternalId> {
        self.active
            .as_mut()
            .and_then(|active| active.translator.take_completed_fork_cursor())
    }
}

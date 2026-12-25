use super::*;
use crate::{
    HarnessProcess,
    adapter_pump::session_config::{poll_title, write_config, write_native_rpc},
};
use sage_acp_core::{HarnessAdapter, NativeRpcIntent, NativeRpcReply};
use sage_acp_protocol::session_config::ConfigIntent;

type IdleSession<'a, H> = (
    &'a mut <H as HarnessProcess>::Adapter,
    &'a mut <H as HarnessProcess>::Input,
    bool,
);

impl<H: HarnessProcess> FirstTurnWorkerState<H> {
    fn adapter(&self) -> Option<&H::Adapter> {
        match self {
            Self::Idle(idle) => Some(&idle.parts.adapter),
            Self::Prepared { turn, .. } => Some(&turn.parts.parts.adapter),
            Self::Reusable(parts) => Some(&parts.completed.adapter),
            Self::Active(active) => Some(active.turn.driver.adapter()),
            _ => None,
        }
    }

    fn adapter_mut(&mut self) -> Option<&mut H::Adapter> {
        match self {
            Self::Idle(idle) => Some(&mut idle.parts.adapter),
            Self::Prepared { turn, .. } => Some(&mut turn.parts.parts.adapter),
            Self::Reusable(parts) => Some(&mut parts.completed.adapter),
            Self::Active(active) => Some(active.turn.driver.adapter_mut()),
            _ => None,
        }
    }

    fn idle_session(&mut self) -> Option<IdleSession<'_, H>> {
        match self {
            Self::Idle(idle) => Some((
                &mut idle.parts.adapter,
                &mut idle.transport,
                idle.idle_decoder.is_frame_aligned(),
            )),
            Self::Reusable(parts) => Some((
                &mut parts.completed.adapter,
                &mut parts.transport,
                parts.completed.idle_decoder.is_frame_aligned(),
            )),
            _ => None,
        }
    }

    pub(crate) fn request_command_refresh(&self) -> Result<(), HostError> {
        if matches!(self, Self::Prepared { .. }) {
            return Err(HostError::State);
        }
        let adapter = self.adapter().ok_or(HostError::State)?;
        adapter.available_commands().request_refresh();
        Ok(())
    }
    pub(crate) fn poll_idle_title(&mut self, cancel: bool) -> Result<bool, HostError> {
        self.idle_session()
            .map_or(Ok(false), |(adapter, transport, _)| {
                poll_title(adapter, cancel, transport)
            })
    }

    pub(crate) fn begin_configure<Auth>(
        &mut self,
        context: &FirstTurnWorkerContext<Auth>,
        intent: &ConfigIntent,
        deadline: std::time::Instant,
    ) -> Result<(), HostError> {
        if context.mailbox.reader_terminal_queued() {
            return Err(HostError::RecoveryRequired);
        }
        if std::time::Instant::now() >= deadline {
            return Err(HostError::Deadline);
        }
        if intent.owner != context.owner {
            return Err(HostError::Intent);
        }
        if self.config_pending() {
            return Err(HostError::State);
        }
        if let Some((adapter, transport, _)) = self.idle_session() {
            return write_config(adapter, transport, intent);
        }
        match self {
            Self::Active(active) if active.stdout_allowed() => {
                active.turn.driver.begin_configure_session(intent)
            }
            _ => Err(HostError::State),
        }
    }

    pub(crate) fn config_pending(&self) -> bool {
        self.adapter().is_some_and(H::Adapter::config_pending)
    }

    pub(crate) fn native_rpc_pending(&self) -> bool {
        self.adapter().is_some_and(H::Adapter::native_rpc_pending)
    }

    pub(crate) fn take_native_rpc_reply(&mut self) -> Option<NativeRpcReply> {
        self.adapter_mut()?.take_native_rpc_reply()
    }

    pub(crate) fn abandon_passive_read(&mut self) {
        if let Some(adapter) = self.adapter_mut() {
            adapter.abandon_passive_read();
        }
    }

    pub(crate) fn begin_native_rpc<Auth>(
        &mut self,
        context: &FirstTurnWorkerContext<Auth>,
        intent: &NativeRpcIntent,
        deadline: std::time::Instant,
    ) -> Result<(), HostError> {
        if context.mailbox.reader_terminal_queued() || std::time::Instant::now() >= deadline {
            return Err(HostError::RecoveryRequired);
        }
        if intent.owner != context.owner || self.native_rpc_pending() {
            return Err(HostError::Intent);
        }
        if let Some((adapter, transport, frame_aligned)) = self.idle_session() {
            return write_native_rpc(adapter, transport, &intent.request, frame_aligned);
        }
        match self {
            Self::Active(active) if active.stdout_allowed() => {
                active.turn.driver.begin_native_rpc(intent)
            }
            _ => Err(HostError::State),
        }
    }
}

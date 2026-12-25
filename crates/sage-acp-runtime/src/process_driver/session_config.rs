use super::{HarnessProcess, ProcessAdapterDriver, TreeLeaseOwner};
use crate::{AdapterBatchJournal, HostError};
use sage_acp_core::{HarnessAdapter, NativeRpcIntent, NativeRpcRequest};
use sage_acp_protocol::session_config::ConfigIntent;

impl<H: HarnessProcess, J: AdapterBatchJournal, L: TreeLeaseOwner> ProcessAdapterDriver<H, J, L> {
    pub(crate) fn adapter(&self) -> &H::Adapter {
        &self.pump.adapter
    }

    pub(crate) fn adapter_mut(&mut self) -> &mut H::Adapter {
        &mut self.pump.adapter
    }

    pub(crate) fn begin_configure_session(
        &mut self,
        intent: &ConfigIntent,
    ) -> Result<(), HostError> {
        if intent.owner != self.owner {
            return Err(HostError::Intent);
        }
        if self.adapter().config_pending() {
            return Err(HostError::State);
        }
        self.pump.write_session_config(&mut self.transport, intent)
    }

    pub(crate) fn begin_native_rpc(&mut self, intent: &NativeRpcIntent) -> Result<(), HostError> {
        if intent.owner != self.owner || self.adapter().native_rpc_pending() {
            return Err(HostError::Intent);
        }
        match &intent.request {
            NativeRpcRequest::RefreshCommands | NativeRpcRequest::ForkSession => {
                Err(HostError::State)
            }
            NativeRpcRequest::ReleaseFork { fork, committed } => self
                .adapter_mut()
                .defer_fork_release(fork, *committed)
                .then_some(())
                .ok_or(HostError::State),
            request => self.pump.write_native_rpc(&mut self.transport, request),
        }
    }
}

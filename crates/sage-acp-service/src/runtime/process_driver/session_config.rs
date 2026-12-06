use super::{ProcessAdapterDriver, ProcessTreeControl, StdinTransport, TreeLeaseOwner};
use crate::runtime::{AdapterBatchJournal, HostError};
use sage_acp_core::adapter::{HarnessAdapter, ResourceMapper};
use sage_acp_protocol::session_config::ConfigIntent;

impl<A, J, R, T, C, L> ProcessAdapterDriver<A, J, R, T, C, L>
where
    A: HarnessAdapter,
    J: AdapterBatchJournal,
    R: ResourceMapper,
    T: StdinTransport,
    C: ProcessTreeControl,
    L: TreeLeaseOwner,
{
    pub(crate) fn request_command_refresh(&self) {
        self.pump.request_command_refresh();
    }
    pub(crate) fn begin_configure_session(
        &mut self,
        intent: &ConfigIntent,
    ) -> Result<(), HostError> {
        if intent.owner != self.owner {
            return Err(HostError::Intent);
        }
        if self.pump.config_pending() {
            return Err(HostError::State);
        }
        self.pump.write_session_config(&mut self.transport, intent)
    }

    pub(crate) fn config_pending(&self) -> bool {
        self.pump.config_pending()
    }
    pub(crate) fn native_rpc_pending(&self) -> bool {
        self.pump.native_rpc_pending()
    }
    pub(crate) fn take_native_rpc_reply(&mut self) -> Option<sage_acp_core::goal::NativeRpcReply> {
        self.pump.take_native_rpc_reply()
    }
    pub(crate) fn abandon_passive_read(&mut self) {
        self.pump.abandon_passive_read();
    }
    pub(crate) fn begin_native_rpc(
        &mut self,
        intent: &sage_acp_core::goal::NativeRpcIntent,
    ) -> Result<(), HostError> {
        if intent.owner != self.owner || self.pump.native_rpc_pending() {
            return Err(HostError::Intent);
        }
        match &intent.request {
            sage_acp_core::goal::NativeRpcRequest::RefreshCommands => Err(HostError::State),
            sage_acp_core::goal::NativeRpcRequest::Goal(action) => {
                self.pump.write_goal(&mut self.transport, action.clone())
            }
            sage_acp_core::goal::NativeRpcRequest::UsageRead => {
                self.pump.write_usage_read(&mut self.transport)
            }
            sage_acp_core::goal::NativeRpcRequest::Read(read) => {
                self.pump.write_child(&mut self.transport, read)
            }
            sage_acp_core::goal::NativeRpcRequest::BackgroundTerminals(action) => {
                self.pump.write_terminals(&mut self.transport, action)
            }
            sage_acp_core::goal::NativeRpcRequest::ForkSession => Err(HostError::State),
            sage_acp_core::goal::NativeRpcRequest::Control(control) => {
                self.pump.write_control(&mut self.transport, control)
            }
            sage_acp_core::goal::NativeRpcRequest::ReleaseFork { fork, committed } => {
                if self.pump.defer_fork_release(fork, *committed) {
                    Ok(())
                } else {
                    Err(HostError::State)
                }
            }
        }
    }
}

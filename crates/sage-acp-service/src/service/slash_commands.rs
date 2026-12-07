use super::*;
impl AcpService {
    pub fn refresh_commands(
        &self,
        owner: sage_acp_protocol::scheduler::RuntimeOwner,
    ) -> Result<(), sage_acp_runtime::HostError> {
        let lane = self
            .lane_for(&owner)
            .ok_or(sage_acp_runtime::HostError::Unavailable)?;
        let host = lane
            .runtime
            .for_owner(&owner)
            .map_err(|_| sage_acp_runtime::HostError::Unavailable)?;
        host.native_rpc(sage_acp_core::goal::NativeRpcIntent {
            owner,
            request: sage_acp_core::goal::NativeRpcRequest::RefreshCommands,
        })?;
        Ok(())
    }
    pub fn set_commands_notice_sink(&self, sink: sage_acp_core::command_list::CommandNoticeSink) {
        for lane in self.lanes() {
            lane.runtime.commands.set_sink(sink.clone());
        }
    }
    pub fn available_commands(
        &self,
        owner: &sage_acp_protocol::scheduler::RuntimeOwner,
    ) -> Option<std::sync::Arc<sage_acp_core::command_list::CommandState>> {
        let lane = self.lane_for(owner)?;
        lane.runtime.for_owner(owner).ok()?;
        lane.runtime.commands.snapshot(owner)
    }
}

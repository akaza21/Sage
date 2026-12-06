use super::*;
impl AcpService {
    pub fn refresh_commands(
        &self,
        owner: sage_acp_protocol::scheduler::RuntimeOwner,
    ) -> Result<(), crate::runtime::HostError> {
        let lane = self
            .lane_for(&owner)
            .ok_or(crate::runtime::HostError::Unavailable)?;
        let host = lane
            .runtime
            .for_owner(&owner)
            .map_err(|_| crate::runtime::HostError::Unavailable)?;
        host.native_rpc(crate::goal::NativeRpcIntent {
            owner,
            request: crate::goal::NativeRpcRequest::RefreshCommands,
        })?;
        Ok(())
    }
    pub fn set_commands_notice_sink(&self, sink: crate::slash_commands::CommandNoticeSink) {
        for lane in self.lanes() {
            lane.runtime.commands.set_sink(sink.clone());
        }
    }
    pub fn available_commands(
        &self,
        owner: &sage_acp_protocol::scheduler::RuntimeOwner,
    ) -> Option<std::sync::Arc<crate::slash_commands::CommandState>> {
        let lane = self.lane_for(owner)?;
        lane.runtime.for_owner(owner).ok()?;
        lane.runtime.commands.snapshot(owner)
    }
}

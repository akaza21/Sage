use super::*;
impl AcpService {
    pub fn set_commands_notice_sink(&self, sink: sage_acp_core::OwnerNoticeSink) {
        for lane in self.lanes() {
            lane.runtime.commands.set_sink(sink.clone());
        }
    }
    pub fn set_mcp_notice_sink(&self, sink: sage_acp_core::OwnerNoticeSink) {
        for lane in self.lanes() {
            lane.runtime.mcp.set_sink(sink.clone());
        }
    }
    pub fn available_commands(
        &self,
        owner: &sage_acp_protocol::scheduler::RuntimeOwner,
    ) -> Option<std::sync::Arc<sage_acp_core::CommandState>> {
        let lane = self.lane_for(owner)?;
        lane.runtime.for_owner(owner).ok()?;
        lane.runtime.commands.snapshot(owner)
    }
}

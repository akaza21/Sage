use sage_acp_protocol::scheduler::RuntimeOwner;

use crate::owner_channel::OwnerChannel;

/// Tells when the MCP servers of a live session have changed.
pub type McpChannel = OwnerChannel<u64>;

impl McpChannel {
    pub fn update(&self, owner: &RuntimeOwner, revision: u64) {
        self.change(owner, |known| {
            revision > std::mem::replace(known, revision.max(*known))
        });
    }
}

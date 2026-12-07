use super::*;
use sage_acp_core::{
    goal::NativeRpcReply,
    mcp::inventory::{McpAuthUrl, McpInventory},
};
use sage_acp_protocol::{
    contract::SafeText, scheduler::RuntimeOwner, session_control::SessionControl,
};

impl AcpService {
    pub fn read_mcp_servers(
        &self,
        owner: RuntimeOwner,
    ) -> Result<McpInventory, SessionControlError> {
        match self.session_control_reply(owner, SessionControl::ReadMcpServers)? {
            NativeRpcReply::McpServers(inventory) => Ok(inventory),
            NativeRpcReply::TooLarge => Err(SessionControlError::Refused(
                SafeText::new(
                    "controlSummary",
                    "The harness reported more MCP server detail than Sage can show.",
                )
                .ok(),
            )),
            _ => Err(SessionControlError::RecoveryRequired(None)),
        }
    }

    pub fn reload_mcp_servers(
        &self,
        owner: RuntimeOwner,
    ) -> Result<McpInventory, SessionControlError> {
        self.change_then_read(
            owner,
            SessionControl::ReloadMcpServers,
            "The MCP configuration was reloaded, but the server list did not arrive in time.",
        )
    }

    pub fn reconnect_mcp_server(
        &self,
        owner: RuntimeOwner,
        name: sage_acp_protocol::contract::RequiredText<128>,
    ) -> Result<McpInventory, SessionControlError> {
        self.change_then_read(
            owner,
            SessionControl::ReconnectMcpServer { name },
            "The server was reconnected, but the server list did not arrive in time.",
        )
    }

    fn change_then_read(
        &self,
        owner: RuntimeOwner,
        control: SessionControl,
        late: &str,
    ) -> Result<McpInventory, SessionControlError> {
        match self.session_control_reply(owner.clone(), control)? {
            NativeRpcReply::Controlled(_) => {
                self.read_mcp_servers(owner).map_err(|error| match error {
                    SessionControlError::Late => {
                        SessionControlError::Refused(SafeText::new("controlSummary", late).ok())
                    }
                    other => other,
                })
            }
            _ => Err(SessionControlError::RecoveryRequired(None)),
        }
    }

    pub fn sign_in_mcp_server(
        &self,
        owner: RuntimeOwner,
        name: sage_acp_protocol::contract::RequiredText<128>,
    ) -> Result<McpAuthUrl, SessionControlError> {
        match self.session_control_reply(owner, SessionControl::SignInMcpServer { name })? {
            NativeRpcReply::McpSignIn(url) => Ok(url),
            _ => Err(SessionControlError::RecoveryRequired(None)),
        }
    }

    pub fn set_mcp_notice_sink(&self, sink: sage_acp_core::mcp::McpNoticeSink) {
        for lane in self.lanes() {
            lane.runtime.mcp.set_sink(sink.clone());
        }
    }
}

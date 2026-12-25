use sage_acp_protocol::intent::BindingId;

use super::{AcpService, SessionDispatchError};

impl AcpService {
    pub fn dispatch_session_close(
        &self,
        binding_id: &BindingId,
        command: sage_acp_store::CloseSessionCommand,
    ) -> Result<sage_acp_runtime::HostOutcome, SessionDispatchError> {
        let binding = self
            .session_operation_binding(binding_id)
            .map_err(|_| SessionDispatchError::Binding)?;
        self.revoke_browser_chat(&command.project_id, &command.chat_id);
        binding
            .dispatch_close(self, command)
            .map_err(SessionDispatchError::Operation)
    }
}

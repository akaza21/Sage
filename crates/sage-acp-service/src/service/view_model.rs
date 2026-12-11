use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_ui_model::{AccessModeViewModel, project_access_mode};

use super::AcpService;
use super::registry::access::admitted_access_modes_for_binding;

impl AcpService {
    /// Resolves admitted access candidates, effective mode, and any loud
    /// `AccessDowngrade` for a binding using `sage-ui-model`.
    pub fn resolve_composer_access(
        &self,
        binding_id: &str,
        chosen_chat_access: Option<SessionAccessMode>,
        default_binding_access: Option<SessionAccessMode>,
    ) -> AccessModeViewModel {
        let admitted = admitted_access_modes_for_binding(self.binding_registry(), binding_id);
        project_access_mode(&admitted, chosen_chat_access, default_binding_access)
    }
}

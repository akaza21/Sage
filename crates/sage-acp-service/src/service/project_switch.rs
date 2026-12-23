use std::time::Instant;

use sage_acp_protocol::contract::SageProjectId;
use sage_acp_runtime::HostError;

use super::AcpService;

impl AcpService {
    pub fn project_switched(&self, active_project: &SageProjectId) -> Result<(), HostError> {
        self.file_stages
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear_chats();
        self.revoke_browser_other_projects(active_project);
        let deadline = Instant::now() + sage_acp_core::close_budget();
        for lane in self.lanes() {
            if let Some(runtime) = lane.runtime.active() {
                runtime.project_switched_until(active_project.clone(), deadline)?;
            }
        }
        for lane in self.lanes() {
            lane.scheduler.project_switched(active_project);
        }
        self.codex_auth.invalidate();
        if let Some(notifier) = &self.notifier {
            notifier.set_active_project(active_project.clone());
        }
        Ok(())
    }
}

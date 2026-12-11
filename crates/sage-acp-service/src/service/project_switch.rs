use std::time::{Duration, Instant};

use sage_acp_protocol::contract::SageProjectId;
use sage_acp_runtime::HostError;

use super::{AcpService, shutdown::map_discovery_shutdown};

pub(super) fn coordinate_project_switch<Now, Discovery, Runtime, Advance>(
    deadline: Instant,
    mut now: Now,
    discovery: Discovery,
    runtime: Runtime,
    advance: Advance,
) -> Result<(), HostError>
where
    Now: FnMut() -> Instant,
    Discovery: FnOnce(Instant) -> Result<(), HostError>,
    Runtime: FnOnce(Instant, Duration) -> Result<(), HostError>,
    Advance: FnOnce(),
{
    if deadline.saturating_duration_since(now()).is_zero() {
        return Err(HostError::Deadline);
    }
    discovery(deadline)?;
    let runtime_remaining = deadline.saturating_duration_since(now());
    if runtime_remaining.is_zero() {
        return Err(HostError::Deadline);
    }
    runtime(deadline, runtime_remaining)?;
    if now() >= deadline {
        return Err(HostError::Deadline);
    }
    advance();
    Ok(())
}

impl AcpService {
    pub fn project_switched(&self, active_project: &SageProjectId) -> Result<(), HostError> {
        self.file_stages
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear_chats();
        self.revoke_browser_other_projects(active_project);
        let deadline = Instant::now() + sage_acp_core::close_budget();
        coordinate_project_switch(
            deadline,
            Instant::now,
            |deadline| {
                self.codex_discovery
                    .project_switched_until(deadline)
                    .map_err(map_discovery_shutdown)
            },
            |deadline, _remaining| {
                for lane in self.lanes() {
                    if let Some(runtime) = lane.runtime.active() {
                        runtime.project_switched_until(active_project.clone(), deadline)?;
                    }
                }
                Ok(())
            },
            || {
                for lane in self.lanes() {
                    lane.scheduler.project_switched(active_project);
                }
                self.codex_auth.invalidate();
                if let Some(notifier) = &self.notifier {
                    notifier.set_active_project(active_project.clone());
                }
            },
        )
    }
}

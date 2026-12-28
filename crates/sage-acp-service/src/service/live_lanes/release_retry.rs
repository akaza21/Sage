use std::time::{Duration, Instant};

use sage_acp_protocol::{
    contract::{SageChatId, SageProjectId},
    scheduler::RuntimeOwner,
};

use super::{AcpService, ChatRuntimeRelease, explicit_close_deadline};

const LANE_BUSY_RETRY: Duration = Duration::from_millis(25);

impl AcpService {
    pub async fn release_project_runtimes(
        &self,
        project: &SageProjectId,
    ) -> Result<(), ChatRuntimeRelease> {
        self.release_unless_working(|owner| &owner.project_id == project)
            .await
    }

    pub async fn release_unless_working(
        &self,
        is_here: impl Fn(&RuntimeOwner) -> bool,
    ) -> Result<(), ChatRuntimeRelease> {
        let active = self.lanes.iter().filter_map(|lane| lane.scheduler.active());
        let active = active.map(|active| active.tree);
        let recovering = self.lanes.iter().filter_map(|lane| lane.recovery_owner());
        let active: Vec<_> = active.filter(&is_here).collect();
        let is_working = || active.iter().any(|owner| self.runs_background_work(owner));
        if sage_core::blocking::in_place(is_working) {
            return Err(ChatRuntimeRelease::TurnRunning);
        }
        for owner in active.iter().cloned().chain(recovering.filter(&is_here)) {
            let deadline = explicit_close_deadline();
            self.release_chat_runtime_until(&owner.project_id, &owner.chat_id, deadline, || true)
                .await?;
        }
        Ok(())
    }

    pub async fn release_chat_runtime_until(
        &self,
        project: &SageProjectId,
        chat: &SageChatId,
        deadline: Instant,
        still_wanted: impl Fn() -> bool,
    ) -> Result<(), ChatRuntimeRelease> {
        loop {
            let outcome = sage_core::blocking::in_place(|| {
                self.release_chat_runtime(project, chat, deadline, &still_wanted)
            });
            match outcome {
                Err(ChatRuntimeRelease::LaneBusy | ChatRuntimeRelease::ControlRunning)
                    if Instant::now() + LANE_BUSY_RETRY < deadline =>
                {
                    tokio::time::sleep(LANE_BUSY_RETRY).await;
                }
                outcome => return outcome,
            }
        }
    }
}

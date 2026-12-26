use sage_acp_core::{
    GoalAction, GoalCommand, GoalState, NativeRpcReply, NativeRpcRequest, OwnerNoticeSink,
};
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_runtime::HostError;
use sage_acp_store::{AcpChatPage, StoreError};

use super::{AcpService, page_bytes::PageBytes};

impl AcpService {
    pub fn mutate_goal(
        &self,
        owner: RuntimeOwner,
        action: GoalAction,
    ) -> Result<Option<GoalCommand>, HostError> {
        let lane = self.lane_for(&owner).ok_or(HostError::Intent)?;
        let host = lane
            .runtime
            .for_owner(&owner)
            .map_err(|_| HostError::Intent)?;
        let goal = self
            .stored_capabilities(&owner)
            .map_err(|_| HostError::Intent)?
            .ok_or(HostError::Intent)?
            .goal;
        let (offered, needs_goal) = match &action {
            GoalAction::Set { .. } => (goal.set, false),
            GoalAction::PauseExisting => (goal.pause, true),
            GoalAction::ClearExisting => (goal.clear, goal.observes),
        };
        let has_goal = || {
            let current = lane.runtime.goal.snapshot(&owner);
            matches!(current, Some(GoalState::Goal { .. }))
        };
        if !offered || (needs_goal && !has_goal()) {
            return Err(HostError::Intent);
        }
        match self.native_rpc(&owner, &host, NativeRpcRequest::Goal(action), false)? {
            NativeRpcReply::GoalApplied => Ok(None),
            NativeRpcReply::GoalCommand(command) => Ok(Some(command)),
            _ => Err(HostError::RecoveryRequired),
        }
    }

    pub fn set_goal_notice_sink(&self, sink: OwnerNoticeSink) {
        for lane in self.lanes() {
            lane.runtime.goal.set_sink(sink.clone());
        }
    }

    pub(super) fn compose_goal(
        &self,
        page: &mut AcpChatPage,
        size: &PageBytes,
    ) -> Result<(), StoreError> {
        let supported = page
            .current_session()
            .is_some_and(|session| session.capabilities.goal.supported());
        page.goal = if supported {
            page.current_owner()
                .and_then(|owner| {
                    let runtime = self.lane_for(&owner)?.runtime;
                    runtime.for_owner(&owner).ok()?;
                    Some(runtime.goal.snapshot(&owner).unwrap_or(GoalState::Loading))
                })
                .unwrap_or(GoalState::Offline)
        } else {
            GoalState::Unsupported
        };
        if !size.fit(page)? {
            page.goal = GoalState::Unavailable;
        }
        size.require(page)
    }
}

use super::*;
use sage_acp_core::{
    GoalAction, GoalNoticeSink, GoalState, NativeRpcIntent, NativeRpcReply, NativeRpcRequest,
};
use sage_acp_protocol::scheduler::RuntimeOwner;

impl AcpService {
    #[cfg(any(test, feature = "test-support"))]
    pub fn compose_goal_for_test(&self, page: &mut AcpChatPage) {
        self.compose_goal(page);
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn goal_channel_for_test(&self) -> std::sync::Arc<sage_acp_core::GoalChannel> {
        std::sync::Arc::clone(&self.lane_at(0).runtime.goal)
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn install_goal_test_runtime(
        &self,
        owner: RuntimeOwner,
        host: std::sync::Arc<sage_acp_runtime::RuntimeHost>,
        goal: GoalState,
    ) {
        let lane = self.lane_at(0);
        lane.runtime.reserve_start(owner.clone()).unwrap();
        lane.runtime.goal.update(&owner, goal);
        lane.runtime.finish_start(&owner, host).unwrap();
        lane.runtime.publish_start(&owner).unwrap();
    }
    pub fn mutate_goal(
        &self,
        owner: RuntimeOwner,
        action: GoalAction,
    ) -> Result<Option<sage_acp_core::GoalCommand>, sage_acp_runtime::HostError> {
        let lane = self
            .lane_for(&owner)
            .ok_or(sage_acp_runtime::HostError::Intent)?;
        let host = lane
            .runtime
            .for_owner(&owner)
            .map_err(|_| sage_acp_runtime::HostError::Intent)?;
        let json = sage_acp_store::session_capabilities_json(
            &self.database,
            owner.session_id.as_str(),
            owner.project_id.as_str(),
            owner.chat_id.as_str(),
        )
        .map_err(|_| sage_acp_runtime::HostError::Intent)?
        .ok_or(sage_acp_runtime::HostError::Intent)?;
        if json.len() > sage_core::limits::LIMITS.wire.capability_metadata_bytes as usize {
            return Err(sage_acp_runtime::HostError::Intent);
        }
        let capabilities: sage_acp_protocol::intent::CapabilitySnapshotV1 =
            serde_json::from_str(&json).map_err(|_| sage_acp_runtime::HostError::Intent)?;
        if (capabilities.goal.observes || matches!(action, GoalAction::PauseExisting))
            && !matches!(action, GoalAction::Set { .. })
            && !matches!(
                lane.runtime.goal.snapshot(&owner),
                Some(GoalState::Goal { .. })
            )
        {
            return Err(sage_acp_runtime::HostError::Intent);
        }
        let admitted = match &action {
            GoalAction::Set { .. } => capabilities.goal.set,
            GoalAction::PauseExisting => capabilities.goal.pause,
            GoalAction::ClearExisting => capabilities.goal.clear,
        };
        if !admitted {
            return Err(sage_acp_runtime::HostError::Intent);
        }
        let result = host.native_rpc(NativeRpcIntent {
            owner: owner.clone(),
            request: NativeRpcRequest::Goal(action),
        });
        if matches!(
            result,
            Err(sage_acp_runtime::HostError::Unavailable
                | sage_acp_runtime::HostError::Closed
                | sage_acp_runtime::HostError::Deadline
                | sage_acp_runtime::HostError::DeliveryUnknown
                | sage_acp_runtime::HostError::RecoveryRequired)
        ) {
            self.retain_config_effect_recovery(owner, host);
        }
        goal_reply(result)
    }
    pub fn set_goal_notice_sink(&self, sink: GoalNoticeSink) {
        for lane in self.lanes() {
            lane.runtime.goal.set_sink(sink.clone());
        }
    }

    pub fn goal_snapshot_for_owner(&self, owner: &RuntimeOwner) -> Option<GoalState> {
        self.lane_for(owner)
            .and_then(|lane| lane.runtime.goal.snapshot(owner))
    }

    pub(super) fn compose_goal(&self, page: &mut AcpChatPage) {
        page.goal = GoalState::Unsupported;
        let Some(session) = page
            .sessions
            .as_slice()
            .iter()
            .find(|session| Some(&session.id) == page.current_session_id.as_ref())
        else {
            return;
        };
        if !session.capabilities.goal.supported() {
            return;
        }
        let Some(runtime_epoch) = session.runtime_epoch else {
            page.goal = GoalState::Offline;
            return;
        };
        let owner = RuntimeOwner {
            project_id: page.project_id.clone(),
            chat_id: page.chat_id.clone(),
            session_id: session.id.clone(),
            runtime_epoch,
        };
        page.goal = match self.lane_for(&owner) {
            Some(lane) if lane.runtime.for_owner(&owner).is_ok() => lane
                .runtime
                .goal
                .snapshot(&owner)
                .unwrap_or(GoalState::Loading),
            _ => GoalState::Offline,
        };
    }

    pub(super) fn fit_goal_to_page_budget(
        &self,
        page: &mut AcpChatPage,
        size: &PageBytes,
    ) -> Result<(), StoreError> {
        fit_goal_to_page_budget(
            page,
            size,
            sage_core::limits::LIMITS.durable.history_page_bytes as usize,
        )
    }
}

fn goal_reply(
    result: Result<NativeRpcReply, sage_acp_runtime::HostError>,
) -> Result<Option<sage_acp_core::GoalCommand>, sage_acp_runtime::HostError> {
    match result {
        Ok(NativeRpcReply::GoalApplied) => Ok(None),
        Ok(NativeRpcReply::GoalCommand(command)) => Ok(Some(command)),
        Ok(
            NativeRpcReply::TurnsPage(_)
            | NativeRpcReply::SessionsPage(_)
            | NativeRpcReply::TooLarge
            | NativeRpcReply::Rejected
            | NativeRpcReply::Forked(_)
            | NativeRpcReply::Released
            | NativeRpcReply::UsageRead
            | NativeRpcReply::BackgroundTerminals(_)
            | NativeRpcReply::TerminalsStopped
            | NativeRpcReply::Controlled(_)
            | NativeRpcReply::ControlRefused(_)
            | NativeRpcReply::FileRewindPlan(_)
            | NativeRpcReply::McpServers(_)
            | NativeRpcReply::McpSignIn(_),
        ) => Err(sage_acp_runtime::HostError::RecoveryRequired),
        Err(error) => Err(error),
    }
}

fn fit_goal_to_page_budget(
    page: &mut AcpChatPage,
    size: &PageBytes,
    limit: usize,
) -> Result<(), StoreError> {
    if size.of(page)? <= limit {
        return Ok(());
    }
    page.goal = GoalState::Unavailable;
    if size.of(page)? <= limit {
        Ok(())
    } else {
        Err(StoreError::Capacity {
            resource: "historyPage",
            limit: sage_core::limits::LIMITS.durable.history_page_bytes,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sage_acp_core::{GoalSnapshot, GoalStatus};
    use sage_acp_protocol::contract::{BoundedVec, ProjectionRevision, SafeText};

    #[test]
    fn goal_reply_accepts_only_the_goal_applied_variant() {
        assert_eq!(goal_reply(Ok(NativeRpcReply::GoalApplied)), Ok(None));
        assert_eq!(
            goal_reply(Err(sage_acp_runtime::HostError::GoalMutationRejected)),
            Err(sage_acp_runtime::HostError::GoalMutationRejected)
        );
    }

    #[test]
    fn max_goal_degrades_when_history_page_has_no_spare_bytes() {
        let mut page = AcpChatPage {
            session_config: None,
            restored_session_config: None,
            session_config_notice: None,
            session_surface: None,
            goal: GoalState::Goal {
                snapshot: GoalSnapshot {
                    objective: "x".repeat(4_000),
                    status: GoalStatus::Active,
                    token_budget: None,
                    tokens_used: 1,
                    time_used_seconds: 1,
                    created_at: None,
                    updated_at: None,
                    progress: None,
                },
            },
            usage: false,
            project_id: SageProjectId::parse("project-goal").unwrap(),
            chat_id: SageChatId::parse("chat-goal").unwrap(),
            title: SafeText::new("chatTitle", "History").unwrap(),
            projection_revision: ProjectionRevision::ZERO,
            current_session_id: None,
            sessions: BoundedVec::default(),
            turns: BoundedVec::default(),
            next_cursor: None,
            forked_from: None,
            forked_from_turn_id: None,
            imported_history: false,
            child_projection_epoch: 0,
            session_notices: Vec::new(),
        };
        let existing_turns = page.turns.clone();
        let full_goal = page.goal.clone();
        page.goal = GoalState::Unavailable;
        let near_bound = serde_json::to_vec(&page).unwrap().len() + 1;
        page.goal = full_goal;
        assert!(serde_json::to_vec(&page).unwrap().len() > near_bound);
        let size = PageBytes::measure(&page).unwrap();
        fit_goal_to_page_budget(&mut page, &size, near_bound).unwrap();
        assert!(matches!(page.goal, GoalState::Unavailable));
        assert_eq!(page.turns, existing_turns);
        assert!(serde_json::to_vec(&page).unwrap().len() <= near_bound);
    }
}

use super::*;
use crate::acp::session_config::{
    NoticeSink,
    choices::{Awaiting, RestoredSessionConfig},
};
use sage_acp_protocol::{
    contract::BoundedVec,
    scheduler::RuntimeOwner,
    session_config::{ConfigIntent, SessionConfig},
};

#[cfg(test)]
mod codex_restore_tests;
#[cfg(test)]
mod page_budget_tests;
mod remember;
mod restore;
#[cfg(test)]
mod restore_race_tests;
#[cfg(test)]
mod restore_tests;
mod stored;
#[cfg(test)]
mod stored_tests;
pub(crate) use stored::QueueError;
#[cfg(test)]
mod tests;

impl AcpService {
    pub(crate) fn set_session_config_notice_sink(&self, sink: NoticeSink) {
        for lane in self.lanes() {
            lane.runtime.config.set_sink(sink.clone());
        }
    }
    pub(crate) fn configure_session(
        &self,
        intent: ConfigIntent,
    ) -> Result<(), crate::acp::runtime::HostError> {
        self.configure_session_until(intent, None)
    }
    /// `deadline` bounds the harness answer; `None` keeps the host's own.
    pub(super) fn configure_session_until(
        &self,
        intent: ConfigIntent,
        deadline: Option<std::time::Instant>,
    ) -> Result<(), crate::acp::runtime::HostError> {
        self.send_config(intent, deadline, false)
    }
    /// A restore change is stored only while it is still the stored value:
    /// a newer pick wins.
    pub(super) fn send_config(
        &self,
        intent: ConfigIntent,
        deadline: Option<std::time::Instant>,
        restoring: bool,
    ) -> Result<(), crate::acp::runtime::HostError> {
        let lane = self
            .lane_for(&intent.owner)
            .ok_or(crate::acp::runtime::HostError::Intent)?;
        let host = lane
            .runtime
            .for_owner(&intent.owner)
            .map_err(|_| crate::acp::runtime::HostError::Intent)?;
        lane.runtime
            .config
            .validate(&intent)
            .map_err(|_| crate::acp::runtime::HostError::Intent)?;
        let next_turn = !restoring && self.model_change_waits_for_turn(&lane, &intent);
        let result = match deadline {
            Some(deadline) => host.configure_session_until(intent.clone(), deadline),
            None if next_turn => host.configure_session_next_turn(intent.clone()),
            None => host.configure_session(intent.clone()),
        };
        // The harness confirmed this choice: it is what a resumed runtime of
        // this session restores. A restored one only while no newer pick
        // replaced it.
        match (result.is_ok(), restoring) {
            (true, false) => self.remember_config_choice(&intent.owner, &intent.mutation),
            (true, true) => self.confirm_restored(&intent.owner, &intent.mutation),
            (false, _) => {}
        }
        if matches!(
            result,
            Err(crate::acp::runtime::HostError::Unavailable
                | crate::acp::runtime::HostError::Closed
                | crate::acp::runtime::HostError::Deadline
                | crate::acp::runtime::HostError::DeliveryUnknown
                | crate::acp::runtime::HostError::RecoveryRequired)
        ) {
            self.retain_config_effect_recovery(intent.owner.clone(), host);
        }
        result.map(|_| ())
    }
    /// A model pick the harness takes between turns: asked while a turn
    /// runs, it waits for the turn's end (the host keeps one, the last).
    fn model_change_waits_for_turn(
        &self,
        lane: &super::live_lanes::Lane<'_>,
        intent: &ConfigIntent,
    ) -> bool {
        let sage_acp_protocol::session_config::ConfigMutation::Option { config_id, .. } =
            &intent.mutation
        else {
            return false;
        };
        let is_model = lane
            .runtime
            .config
            .live_snapshot(&intent.owner)
            .is_some_and(|overlay| {
                overlay
                    .config
                    .config_options
                    .as_slice()
                    .iter()
                    .any(|option| {
                        option.id == *config_id
                            && option
                                .category
                                .as_ref()
                                .is_some_and(|category| category.as_str() == "model")
                    })
            });
        is_model
            && self
                .session_capabilities(&intent.owner)
                .is_some_and(|capabilities| capabilities.model_change_during_turn)
    }
    pub(crate) fn live_owner_of(
        &self,
        session_id: &sage_acp_protocol::contract::SageAgentSessionId,
    ) -> Option<RuntimeOwner> {
        self.lanes()
            .filter(|lane| lane.runtime.is_active())
            .filter_map(|lane| lane.runtime.owner())
            .find(|owner| owner.session_id == *session_id)
    }
    pub(crate) fn cancellable_turn(
        &self,
        owner: &RuntimeOwner,
        generation: sage_acp_protocol::contract::ProjectGeneration,
    ) -> Result<Option<sage_acp_protocol::contract::SageTurnId>, StoreError> {
        let snapshot =
            self.intent_snapshot(owner.project_id.clone(), generation, owner.chat_id.clone())?;
        let current = snapshot.session_id.as_ref() == Some(&owner.session_id)
            && snapshot.runtime_epoch == Some(owner.runtime_epoch)
            && snapshot.turn_state.is_some_and(|state| {
                state.can_transition_to(sage_acp_protocol::lifecycle::TurnState::Cancelling)
            });
        Ok(snapshot.turn_id.filter(|_| current))
    }
    #[cfg(all(test, windows))]
    pub(crate) fn report_session_config_for_test(
        &self,
        owner: &RuntimeOwner,
        config: sage_acp_protocol::session_config::SessionConfig,
    ) {
        let lane = self
            .lane_for(owner)
            .expect("a runtime lane holds the owner");
        lane.runtime.config.reserve(owner.clone());
        lane.runtime.config.update(owner, config).unwrap();
        lane.runtime.config.publish(owner);
    }
    pub(crate) fn live_session_config(
        &self,
        owner: &RuntimeOwner,
    ) -> Option<sage_acp_protocol::session_config::SessionConfigOverlay> {
        self.lane_for(owner)?.runtime.config.live_snapshot(owner)
    }
    pub(super) fn compose_session_config(&self, page: &mut AcpChatPage) -> Result<(), StoreError> {
        page.session_config = None;
        let mut sessions = page.sessions.as_slice().to_vec();
        for session in &mut sessions {
            session.capabilities.config_count = 0;
            if Some(&session.id) != page.current_session_id.as_ref()
                || session.residency != sage_acp_protocol::lifecycle::Residency::Hot
                || !matches!(
                    session.state,
                    sage_acp_protocol::lifecycle::SessionState::Ready
                        | sage_acp_protocol::lifecycle::SessionState::Active
                )
            {
                continue;
            }
            let Some(runtime_epoch) = session.runtime_epoch else {
                continue;
            };
            let owner = RuntimeOwner {
                project_id: page.project_id.clone(),
                chat_id: page.chat_id.clone(),
                session_id: session.id.clone(),
                runtime_epoch,
            };
            let Some(lane) = self.lane_for(&owner) else {
                continue;
            };
            if matches!(
                lane.runtime.for_owner(&owner),
                Ok(_) | Err(super::runtime_slot::RuntimeSlotError::Recovery)
            ) {
                page.session_config = lane.runtime.config.snapshot(&owner);
                session.capabilities.config_count = page
                    .session_config
                    .as_ref()
                    .filter(|c| !c.removed)
                    .map_or(0, |c| c.config.config_options.as_slice().len() as u16);
            }
        }
        page.restored_session_config = None;
        page.session_config_notice = None;
        let target = next_send_target(&sessions, page.current_session_id.as_ref());
        if page.session_config.is_none()
            && let Some((session, awaiting)) = target
        {
            page.restored_session_config =
                self.restored_session_config(&session.id)
                    .map(|config| RestoredSessionConfig {
                        sage_agent_session_id: session.id.clone(),
                        awaiting,
                        config,
                    });
        }
        if let Some((session, _)) = target {
            page.session_config_notice = self.session_config_notice(&session.id);
        }
        page.sessions = BoundedVec::new("sessions", sessions)
            .map_err(|_| StoreError::Corrupt("session config page"))?;
        Ok(())
    }

    pub(super) fn fit_session_config_to_page_budget(
        &self,
        page: &mut AcpChatPage,
        size: &PageBytes,
    ) -> Result<(), StoreError> {
        fit_config_to_page_budget(
            page,
            size,
            sage_core::limits::LIMITS.durable.history_page_bytes as usize,
            |session| self.stored_choices_view(session),
        )
    }
}

/// The session the chat's next send runs, and what has to happen before its
/// stored choices are that session's: the head, resumed or reporting; or,
/// with no head, the session the chat ran last, which the session the send
/// starts goes on from.
fn next_send_target<'a>(
    sessions: &'a [crate::acp::projection::SessionProjection],
    head: Option<&sage_acp_protocol::contract::SageAgentSessionId>,
) -> Option<(&'a crate::acp::projection::SessionProjection, Awaiting)> {
    let Some(head) = head else {
        return sessions
            .iter()
            .rev()
            .find(|session| !session.legacy)
            .map(|session| (session, Awaiting::Start));
    };
    let session = sessions.iter().find(|session| &session.id == head)?;
    let live = session.runtime_epoch.is_some()
        && session.residency == sage_acp_protocol::lifecycle::Residency::Hot;
    Some((
        session,
        if live {
            Awaiting::Report
        } else {
            Awaiting::Resume
        },
    ))
}

/// The bytes the page's session config fields (live config, restored config
/// and notice) take beyond the page without them, when the page is over
/// budget with them: history is loaded again leaving that much room.
pub(super) fn config_reserve(
    page: &mut AcpChatPage,
    size: &PageBytes,
) -> Result<Option<usize>, StoreError> {
    let full = size.of(page)?;
    if full <= sage_core::limits::LIMITS.durable.history_page_bytes as usize {
        return Ok(None);
    }
    let fields = (
        page.session_config.take(),
        page.restored_session_config.take(),
        page.session_config_notice.take(),
    );
    let bare = size.of(page);
    (
        page.session_config,
        page.restored_session_config,
        page.session_config_notice,
    ) = fields;
    Ok(Some(full.saturating_sub(bare?)).filter(|reserve| *reserve > 0))
}

fn fit_config_to_page_budget(
    page: &mut AcpChatPage,
    size: &PageBytes,
    limit: usize,
    stored_only: impl FnOnce(&sage_acp_protocol::contract::SageAgentSessionId) -> Option<SessionConfig>,
) -> Result<(), StoreError> {
    if size.of(page)? <= limit {
        return Ok(());
    }
    if let Some(restored) = page.restored_session_config.take() {
        page.restored_session_config = stored_only(&restored.sage_agent_session_id)
            .map(|config| RestoredSessionConfig { config, ..restored });
        if size.of(page)? <= limit {
            return Ok(());
        }
        page.restored_session_config = None;
        if size.of(page)? <= limit {
            return Ok(());
        }
    }
    if page.session_config_notice.take().is_some() && size.of(page)? <= limit {
        return Ok(());
    }
    Err(StoreError::Capacity {
        resource: "historyPage",
        limit: sage_core::limits::LIMITS.durable.history_page_bytes,
    })
}

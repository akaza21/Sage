use sage_acp_protocol::{
    lifecycle::{Residency, SessionState},
    scheduler::RuntimeOwner,
    session_config::{ConfigIntent, ConfigMutation, SessionConfigOverlay},
};
use sage_acp_runtime::HostError;
use sage_acp_store::{AcpChatPage, Awaiting, RestoredSessionConfig, SessionProjection, StoreError};

use super::{
    AcpService,
    live_lanes::Lane,
    page_bytes::{PAGE_BYTES, PageBytes},
    runtime_slot::RuntimeSlotError,
    session_control::needs_recovery,
};

mod remember;
mod restore;
mod stored;
use restore::category;
pub use stored::QueueError;

impl AcpService {
    pub fn configure_session(&self, intent: ConfigIntent) -> Result<(), HostError> {
        self.send_config(intent, None, false)
    }

    pub(super) fn send_config(
        &self,
        intent: ConfigIntent,
        deadline: Option<std::time::Instant>,
        restoring: bool,
    ) -> Result<(), HostError> {
        let lane = self.lane_for(&intent.owner).ok_or(HostError::Intent)?;
        let host = lane
            .runtime
            .for_owner(&intent.owner)
            .map_err(|_| HostError::Intent)?;
        lane.runtime
            .config
            .validate(&intent)
            .map_err(|_| HostError::Intent)?;
        let next_turn = !restoring && self.model_change_waits_for_turn(&lane, &intent);
        let result = match deadline {
            Some(deadline) => host.configure_session_until(intent.clone(), deadline),
            None if next_turn => host.configure_session_next_turn(intent.clone()),
            None => host.configure_session(intent.clone()),
        };
        match &result {
            Ok(_) if restoring => self.confirm_restored(&intent.owner, &intent.mutation),
            Ok(_) => remember::remember(&self.database, &intent.owner, &intent.mutation),
            Err(error) if needs_recovery(error, false) => {
                self.retain_config_effect_recovery(&intent.owner, &host);
            }
            Err(_) => {}
        }
        result.map(drop)
    }

    fn model_change_waits_for_turn(&self, lane: &Lane<'_>, intent: &ConfigIntent) -> bool {
        let ConfigMutation::Option { config_id, .. } = &intent.mutation else {
            return false;
        };
        lane.runtime
            .config
            .live_snapshot(&intent.owner)
            .is_some_and(|overlay| category(&overlay.config, config_id) == Some("model"))
            && self
                .session_capabilities(&intent.owner)
                .is_some_and(|capabilities| capabilities.model_change_during_turn)
    }

    pub fn live_session_config(&self, owner: &RuntimeOwner) -> Option<SessionConfigOverlay> {
        self.lane_for(owner)?.runtime.config.live_snapshot(owner)
    }

    fn reported_config(&self, page: &AcpChatPage) -> Option<SessionConfigOverlay> {
        let session = page.current_session()?;
        if session.residency != Residency::Hot
            || !matches!(session.state, SessionState::Ready | SessionState::Active)
        {
            return None;
        }
        let owner = page.current_owner()?;
        let runtime = self.lane_for(&owner)?.runtime;
        matches!(
            runtime.for_owner(&owner),
            Ok(_) | Err(RuntimeSlotError::Recovery)
        )
        .then(|| runtime.config.snapshot(&owner))?
    }

    pub(super) fn compose_session_config(&self, page: &mut AcpChatPage) {
        page.session_config = self.reported_config(page);
        let options = page
            .session_config
            .as_ref()
            .filter(|overlay| !overlay.removed)
            .map_or(0, |overlay| overlay.config.config_options.as_slice().len());
        for session in page.sessions.as_mut_slice() {
            let current = Some(&session.id) == page.current_session_id.as_ref();
            session.capabilities.config_count = if current { options as u16 } else { 0 };
        }
        let target =
            next_send_target(page).map(|(session, awaiting)| (session.id.clone(), awaiting));
        page.session_config_notice = target
            .as_ref()
            .and_then(|(session, _)| self.session_config_notice(session));
        page.restored_session_config =
            target
                .filter(|_| page.session_config.is_none())
                .and_then(|(session, awaiting)| {
                    Some(RestoredSessionConfig {
                        config: self.restored_session_config(&session)?,
                        sage_agent_session_id: session,
                        awaiting,
                    })
                });
    }

    pub(super) fn fit_session_config_to_page_budget(
        &self,
        page: &mut AcpChatPage,
        size: &PageBytes,
    ) -> Result<(), StoreError> {
        if size.fit(page)? {
            return Ok(());
        }
        if let Some(restored) = page.restored_session_config.take() {
            page.restored_session_config = self
                .stored_choices_view(&restored.sage_agent_session_id)
                .map(|config| RestoredSessionConfig { config, ..restored });
            if size.fit(page)? {
                return Ok(());
            }
            page.restored_session_config = None;
            if size.fit(page)? {
                return Ok(());
            }
        }
        page.session_config_notice = None;
        size.require(page)
    }
}

fn next_send_target(page: &AcpChatPage) -> Option<(&SessionProjection, Awaiting)> {
    if page.current_session_id.is_none() {
        let started = page.sessions.as_slice().iter().rfind(|it| !it.legacy)?;
        return Some((started, Awaiting::Start));
    }
    let session = page.current_session()?;
    let live = session.runtime_epoch.is_some() && session.residency == Residency::Hot;
    let awaiting = if live {
        Awaiting::Report
    } else {
        Awaiting::Resume
    };
    Some((session, awaiting))
}

pub(super) fn config_reserve(
    page: &mut AcpChatPage,
    size: &PageBytes,
) -> Result<Option<usize>, StoreError> {
    let full = size.of(page)?;
    if full <= PAGE_BYTES {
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

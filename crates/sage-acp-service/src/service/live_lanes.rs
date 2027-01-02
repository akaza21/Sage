use std::{
    ops::Deref,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Instant,
};

use sage_acp_protocol::scheduler::{RuntimeOwner, Scheduler};
use sage_acp_runtime::{JournalHandle, ProjectionPublisher, RuntimeHost, SessionCoordinator};
use sage_core::limits::LIMITS;
use sage_core::sync::lock;

use super::{
    AcpService, CodexSessionError, RuntimeSlot, codex_live::PendingCodexRecovery,
    runtime_slot::RuntimeSlotError,
};

pub const LIVE_RUNTIME_LANES: usize = LIMITS.process.operational_live_trees as usize;

pub fn explicit_close_deadline() -> Instant {
    Instant::now() + sage_acp_core::close_budget()
}

pub(crate) use sage_acp_core::ChatRuntimeRelease;

pub(super) type RecoveryCell = Arc<Mutex<Option<PendingCodexRecovery>>>;

pub(crate) struct LiveLane {
    runtime: Arc<RuntimeSlot>,
    scheduler: Scheduler,
    sessions: SessionCoordinator,
    codex_recovery: RecoveryCell,
    pub(super) activating: AtomicBool,
    last_activation: AtomicU64,
}

impl LiveLane {
    pub(super) fn new(journal: &JournalHandle, publisher: &Arc<dyn ProjectionPublisher>) -> Self {
        let scheduler = Scheduler::new();
        Self {
            runtime: Arc::new(RuntimeSlot::new()),
            sessions: SessionCoordinator::new(
                journal.clone(),
                scheduler.clone(),
                Arc::clone(publisher),
            ),
            scheduler,
            codex_recovery: Arc::new(Mutex::new(None)),
            activating: AtomicBool::new(false),
            last_activation: AtomicU64::new(0),
        }
    }

    fn recovery_owner(&self) -> Option<RuntimeOwner> {
        lock(&self.codex_recovery)
            .as_ref()
            .and_then(PendingCodexRecovery::owner)
    }

    fn has_recovery(&self) -> bool {
        lock(&self.codex_recovery).is_some()
    }

    fn owners(&self) -> impl Iterator<Item = RuntimeOwner> {
        std::iter::once_with(|| self.runtime.owner())
            .chain(std::iter::once_with(|| {
                self.scheduler.active().map(|active| active.tree)
            }))
            .chain(std::iter::once_with(|| self.recovery_owner()))
            .flatten()
    }

    pub(super) fn holds(&self, owner: &RuntimeOwner) -> bool {
        self.owners().any(|held| held == *owner)
    }

    fn holds_session(&self, owner: &RuntimeOwner) -> bool {
        self.owners().any(|held| {
            held.project_id == owner.project_id
                && held.chat_id == owner.chat_id
                && held.session_id == owner.session_id
        })
    }

    fn claim(&self) -> Option<ActivationClaim<'_>> {
        self.activating
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
            .then(|| ActivationClaim { lane: self })
    }

    fn is_free(&self) -> bool {
        self.runtime.is_empty() && self.scheduler.active().is_none() && !self.has_recovery()
    }

    fn answering_while_idle(&self) -> bool {
        !self.has_recovery()
            && self.scheduler.active().is_some_and(|active| {
                !active.turn_reserved
                    && self
                        .runtime
                        .for_owner(&active.tree)
                        .is_ok_and(|host| !host.controls_settled())
            })
    }
}

pub(crate) struct Lane<'a> {
    service: &'a AcpService,
    pub(super) runtime: Arc<RuntimeSlot>,
    pub(super) scheduler: Scheduler,
    pub(crate) sessions: SessionCoordinator,
    pub(super) codex_recovery: RecoveryCell,
    pub(super) eviction: Mutex<Option<sage_acp_runtime::IdleParkClaim>>,
}

impl Deref for Lane<'_> {
    type Target = AcpService;

    fn deref(&self) -> &AcpService {
        self.service
    }
}

pub(crate) struct ActivationClaim<'a> {
    pub(super) lane: &'a LiveLane,
}

impl Drop for ActivationClaim<'_> {
    fn drop(&mut self) {
        self.lane.activating.store(false, Ordering::Release);
    }
}

impl Lane<'_> {
    fn park_or_reclaim(&self, deadline: Instant) {
        if !matches!(self.park_idle_runtime(deadline), Ok(true))
            && self.has_replacement_park_recovery()
        {
            let _ = self.shutdown_codex_recovery(deadline);
        }
    }
}

impl AcpService {
    pub(crate) fn lane_at(&self, index: usize) -> Lane<'_> {
        let lane = &self.lanes[index];
        Lane {
            service: self,
            runtime: Arc::clone(&lane.runtime),
            scheduler: lane.scheduler.clone(),
            sessions: lane.sessions.clone(),
            codex_recovery: Arc::clone(&lane.codex_recovery),
            eviction: Mutex::new(None),
        }
    }

    pub(super) fn lanes(&self) -> impl Iterator<Item = Lane<'_>> {
        (0..self.lanes.len()).map(|index| self.lane_at(index))
    }

    pub(super) fn lane_for(&self, owner: &RuntimeOwner) -> Option<Lane<'_>> {
        self.lanes
            .iter()
            .position(|lane| lane.holds(owner))
            .map(|index| self.lane_at(index))
    }

    pub(super) fn host_for(
        &self,
        owner: &RuntimeOwner,
    ) -> Result<Arc<RuntimeHost>, RuntimeSlotError> {
        self.lane_for(owner)
            .ok_or(RuntimeSlotError::Foreign)?
            .runtime
            .for_owner(owner)
    }

    pub(super) fn latest_live_owner(
        &self,
        serves: impl Fn(&RuntimeOwner) -> bool,
    ) -> Option<RuntimeOwner> {
        self.lanes
            .iter()
            .filter_map(|lane| Some((lane, lane.runtime.owner().filter(|owner| serves(owner))?)))
            .max_by_key(|(lane, _)| lane.last_activation.load(Ordering::Relaxed))
            .map(|(_, owner)| owner)
    }

    pub(super) fn live_runtime_count(&self) -> usize {
        self.lanes
            .iter()
            .filter(|lane| lane.runtime.is_active())
            .count()
    }

    pub(super) fn claim_activation_lane(
        &self,
        owner: &RuntimeOwner,
        deadline: Instant,
    ) -> Result<(Lane<'_>, ActivationClaim<'_>), CodexSessionError> {
        if !self.lanes.iter().any(|lane| lane.holds_session(owner)) {
            self.reclaim_replacement_parks(deadline);
        }
        let candidates = self.activation_candidates(owner);
        for index in candidates {
            let lane = &self.lanes[index];
            let evicting = || {
                lane.scheduler
                    .active()
                    .filter(|_| !lane.holds_session(owner) && !lane.has_recovery())
            };
            if evicting().is_some_and(|active| self.has_pending_work(&active.tree)) {
                continue;
            }
            let Some(claim) = lane.claim() else {
                continue;
            };
            let view = self.lane_at(index);
            let evicted = evicting().and_then(|active| lane.runtime.for_owner(&active.tree).ok());
            if let Some(host) = evicted {
                let Some(park) = host.claim_idle_park() else {
                    continue;
                };
                *lock(&view.eviction) = Some(park);
            }
            lane.last_activation.store(
                sage_core::time::now_millis().max(0) as u64,
                Ordering::Release,
            );
            self.idle_release.note_owner_activated(owner);
            return Ok((view, claim));
        }
        if self.lanes.iter().any(|lane| lane.answering_while_idle()) {
            return Err(CodexSessionError::CapacityAnswering);
        }
        Err(CodexSessionError::Capacity)
    }

    pub fn release_chat_runtime(
        &self,
        project: &sage_acp_protocol::contract::SageProjectId,
        chat: &sage_acp_protocol::contract::SageChatId,
        deadline: Instant,
        still_wanted: impl Fn() -> bool,
    ) -> Result<(), ChatRuntimeRelease> {
        let same = |owner: &RuntimeOwner| &owner.project_id == project && &owner.chat_id == chat;
        for (index, lane) in self.lanes.iter().enumerate() {
            let active = lane.scheduler.active().filter(|active| same(&active.tree));
            let recovering = lane.recovery_owner().as_ref().is_some_and(same);
            if active.is_none() && !recovering {
                continue;
            }
            if active.is_some_and(|active| active.turn_reserved) {
                return Err(ChatRuntimeRelease::TurnRunning);
            }
            let _claim = lane.claim().ok_or(ChatRuntimeRelease::LaneBusy)?;
            if !still_wanted() {
                return Ok(());
            }
            let view = self.lane_at(index);
            if recovering {
                let _ = view.shutdown_codex_recovery(deadline);
            }
            if lane
                .scheduler
                .active()
                .is_some_and(|active| same(&active.tree))
            {
                view.park_or_reclaim(deadline);
            }
            let held = lane.scheduler.active().filter(|active| same(&active.tree));
            if held.as_ref().is_some_and(|active| active.turn_reserved) {
                return Err(ChatRuntimeRelease::TurnRunning);
            }
            if !lane.has_recovery()
                && held.as_ref().is_some_and(|active| {
                    view.runtime
                        .for_owner(&active.tree)
                        .is_ok_and(|host| host.has_shutdown_recovery())
                })
            {
                return Err(ChatRuntimeRelease::ControlRunning);
            }
            if held.is_some() || lane.recovery_owner().as_ref().is_some_and(same) {
                return Err(ChatRuntimeRelease::Unsettled);
            }
        }
        Ok(())
    }

    fn reclaim_replacement_parks(&self, deadline: Instant) {
        let deadline = deadline.min(explicit_close_deadline());
        for (index, lane) in self.lanes.iter().enumerate() {
            if Instant::now() >= deadline {
                break;
            }
            let Some(_claim) = lane.has_recovery().then(|| lane.claim()).flatten() else {
                continue;
            };
            let lane = self.lane_at(index);
            if lane.has_replacement_park_recovery() {
                let _ = lane.shutdown_codex_recovery(deadline);
            }
        }
    }

    fn activation_candidates(&self, owner: &RuntimeOwner) -> Vec<usize> {
        let lanes = || self.lanes.iter().enumerate();
        if let Some(index) = self.lanes.iter().position(|lane| lane.holds_session(owner)) {
            return vec![index];
        }
        let free = lanes().filter(|(_, lane)| lane.is_free());
        let mut order: Vec<_> = free.map(|(index, _)| index).collect();
        let mut idle: Vec<_> = lanes()
            .filter(|(index, _)| self.parks_resumably(*index))
            .map(|(index, lane)| (lane.last_activation.load(Ordering::Acquire), index))
            .collect();
        idle.sort_unstable();
        order.extend(idle.into_iter().map(|(_, index)| index));
        let recovering = lanes().filter(|(_, lane)| lane.has_recovery());
        order.extend(recovering.map(|(index, _)| index));
        order
    }

    fn parks_resumably(&self, index: usize) -> bool {
        let lane = &self.lanes[index];
        lane.scheduler.active().is_some_and(|active| {
            !lane.has_recovery()
                && self.can_resume(&active.tree)
                && self.lane_at(index).can_park_idle_runtime()
        })
    }

    fn can_resume(&self, owner: &RuntimeOwner) -> bool {
        self.session_capabilities(owner)
            .is_some_and(|capabilities| capabilities.resume_session)
    }

    pub(super) fn session_capabilities(
        &self,
        owner: &RuntimeOwner,
    ) -> Option<sage_acp_protocol::intent::CapabilitySnapshotV1> {
        sage_acp_store::external_session_capabilities_json(
            &self.database,
            owner.project_id.as_str(),
            owner.chat_id.as_str(),
            owner.session_id.as_str(),
        )
        .ok()
        .flatten()
        .and_then(|json| serde_json::from_str(&json).ok())
    }
}

mod idle_release;
pub use idle_release::AcpResourceStats;
pub(super) use idle_release::IdleRelease;
mod release_retry;
mod turn_undo;

#[cfg(test)]
#[path = "live_lanes_tests.rs"]
mod tests;

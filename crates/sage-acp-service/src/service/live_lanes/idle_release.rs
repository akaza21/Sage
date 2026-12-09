use std::{
    collections::{HashMap, HashSet},
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use sage_acp_protocol::{contract::SageChatId, scheduler::RuntimeOwner};

use super::{AcpService, ActivationClaim, explicit_close_deadline};
use crate::service::background_terminals::TerminalsError;

const HIDDEN_IDLE: Duration = Duration::from_secs(2 * 60);
const SHOWN_IDLE: Duration = Duration::from_secs(5 * 60);
const PRESSURE_HIDDEN_IDLE: Duration = Duration::from_secs(30);
const PRESSURE_SHOWN_IDLE: Duration = Duration::from_secs(3 * 60);

#[derive(Clone, Copy)]
struct IdleLimits {
    hidden: Duration,
    shown: Duration,
}

const DEFAULT_IDLE_LIMITS: IdleLimits = IdleLimits {
    hidden: HIDDEN_IDLE,
    shown: SHOWN_IDLE,
};
const PRESSURE_IDLE_LIMITS: IdleLimits = IdleLimits {
    hidden: PRESSURE_HIDDEN_IDLE,
    shown: PRESSURE_SHOWN_IDLE,
};

#[derive(Debug, Default)]
pub(crate) struct IdleRelease {
    view: Mutex<View>,
    sweep: Mutex<()>,
    stopped: AtomicBool,
}

#[derive(Debug, Default)]
struct View {
    shown: Option<HashSet<SageChatId>>,
    hidden_since: HashMap<SageChatId, Instant>,
}

impl View {
    #[cfg(test)]
    fn due(&mut self, chat: &SageChatId, idle_since: Instant, now: Instant) -> bool {
        self.due_with(chat, idle_since, now, DEFAULT_IDLE_LIMITS)
    }

    fn due_with(
        &mut self,
        chat: &SageChatId,
        idle_since: Instant,
        now: Instant,
        limits: IdleLimits,
    ) -> bool {
        let idle = now.saturating_duration_since(idle_since);
        if idle >= limits.shown {
            return true;
        }
        let Some(shown) = &self.shown else {
            return false;
        };
        if shown.contains(chat) {
            return false;
        }
        let hidden = self.hidden_since.entry(chat.clone()).or_insert(now);
        idle >= limits.hidden && now.saturating_duration_since(*hidden) >= limits.hidden
    }
}

impl IdleRelease {
    pub(crate) fn stop(&self) {
        self.stopped.store(true, Ordering::Release);
        drop(self.sweep.lock().unwrap_or_else(PoisonError::into_inner));
    }

    pub(crate) fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::Acquire)
    }
}

impl AcpService {
    pub const IDLE_SWEEP_INTERVAL: Duration = Duration::from_secs(15);

    pub fn set_shown_chats(&self, chats: impl IntoIterator<Item = SageChatId>) {
        let now = Instant::now();
        let shown: HashSet<SageChatId> = chats.into_iter().collect();
        sage_acp_core::visibility::set_shown_chat_ids(
            shown.iter().map(|id| id.as_str().to_owned()),
        );
        let mut view = self
            .idle_release
            .view
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        for left in view.shown.take().unwrap_or_default() {
            if !shown.contains(&left) {
                view.hidden_since.entry(left).or_insert(now);
            }
        }
        view.hidden_since.retain(|key, _| !shown.contains(key));
        view.shown = Some(shown);
    }

    pub fn has_active_lanes(&self) -> bool {
        self.lanes
            .iter()
            .any(|lane| lane.scheduler.active().is_some())
    }

    pub fn has_running_turns(&self) -> bool {
        self.lanes
            .iter()
            .any(|lane| lane.scheduler.active().is_some_and(|a| a.turn_reserved))
    }

    pub fn is_idle_release_stopped(&self) -> bool {
        self.idle_release.is_stopped()
    }

    pub fn release_idle_runtimes(&self, now: Instant) -> Option<usize> {
        self.release_idle_runtimes_with_pressure(now, false)
    }

    pub fn release_idle_runtimes_with_pressure(
        &self,
        now: Instant,
        under_memory_pressure: bool,
    ) -> Option<usize> {
        let release = &self.idle_release;
        let _sweep = release.sweep.lock().unwrap_or_else(PoisonError::into_inner);
        if release.is_stopped() {
            return None;
        }
        let limits = if under_memory_pressure {
            PRESSURE_IDLE_LIMITS
        } else {
            DEFAULT_IDLE_LIMITS
        };
        let mut parked = 0;
        for (index, owner, idle_since) in self.idle_runtimes_due_with(now, limits) {
            if release.is_stopped() {
                break;
            }
            let deadline = explicit_close_deadline();
            parked += usize::from(
                self.park_idle_lane_with(index, &owner, idle_since, now, deadline, limits),
            );
        }
        Some(parked)
    }

    #[cfg(test)]
    pub(in crate::service) fn idle_runtimes_due(
        &self,
        now: Instant,
    ) -> Vec<(usize, RuntimeOwner, Instant)> {
        self.idle_runtimes_due_with(now, DEFAULT_IDLE_LIMITS)
    }

    fn idle_runtimes_due_with(
        &self,
        now: Instant,
        limits: IdleLimits,
    ) -> Vec<(usize, RuntimeOwner, Instant)> {
        let active: Vec<_> = self
            .lanes
            .iter()
            .map(|lane| lane.scheduler.active())
            .collect();
        let mut view = self
            .idle_release
            .view
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        view.hidden_since.retain(|chat, _| {
            active
                .iter()
                .flatten()
                .any(|active| &active.tree.chat_id == chat)
        });
        active
            .into_iter()
            .enumerate()
            .filter_map(|(index, active)| {
                let active = active?;
                let idle_since = active.idle_since?;
                view.due_with(&active.tree.chat_id, idle_since, now, limits)
                    .then_some((index, active.tree, idle_since))
            })
            .collect()
    }

    #[cfg(test)]
    pub(in crate::service) fn park_idle_lane(
        &self,
        index: usize,
        owner: &RuntimeOwner,
        idle_since: Instant,
        now: Instant,
        deadline: Instant,
    ) -> bool {
        self.park_idle_lane_with(index, owner, idle_since, now, deadline, DEFAULT_IDLE_LIMITS)
    }

    fn park_idle_lane_with(
        &self,
        index: usize,
        owner: &RuntimeOwner,
        idle_since: Instant,
        now: Instant,
        deadline: Instant,
        limits: IdleLimits,
    ) -> bool {
        if self.runs_background_work(owner) {
            return false;
        }
        let lane = &self.lanes[index];
        if lane
            .activating
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return false;
        }
        let _claim = ActivationClaim { lane };
        let unchanged = lane
            .scheduler
            .active()
            .is_some_and(|active| &active.tree == owner && active.idle_since == Some(idle_since));
        let still_due = || {
            self.idle_release
                .view
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .due_with(&owner.chat_id, idle_since, now, limits)
        };
        if !unchanged || !still_due() || !self.parks_resumably(index) {
            return false;
        }
        self.lane_at(index).park_or_reclaim(deadline);
        let released = !lane.has_recovery()
            && lane
                .scheduler
                .active()
                .is_none_or(|active| &active.tree != owner);
        if !released {
            tracing::warn!("an idle Chat's runtime park did not settle");
        }
        released
    }

    fn runs_background_work(&self, owner: &RuntimeOwner) -> bool {
        let listed = sage_acp_store::runs_background_work(
            &self.database,
            owner.project_id.as_str(),
            owner.chat_id.as_str(),
            owner.session_id.as_str(),
        );
        match listed {
            Ok(false) => {}
            Ok(true) => return true,
            Err(_) => {
                tracing::warn!("an idle Chat's session surface is unreadable; keeping its runtime");
                return true;
            }
        }
        if !self
            .session_capabilities(owner)
            .is_some_and(|capabilities| capabilities.native_background_terminals)
        {
            return false;
        }
        match self.idle_terminals(owner) {
            Ok(terminals) => !terminals.is_empty(),
            Err(TerminalsError::RecoveryRequired) => true,
            Err(TerminalsError::Rejected | TerminalsError::Stale) => false,
        }
    }
}

#[cfg(test)]
#[path = "idle_release_tests.rs"]
mod tests;

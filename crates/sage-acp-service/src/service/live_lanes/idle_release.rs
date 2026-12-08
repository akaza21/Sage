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
    fn due(&mut self, chat: &SageChatId, idle_since: Instant, now: Instant) -> bool {
        let idle = now.saturating_duration_since(idle_since);
        if idle >= SHOWN_IDLE {
            return true;
        }
        let Some(shown) = &self.shown else {
            return false;
        };
        if shown.contains(chat) {
            return false;
        }
        let hidden = self.hidden_since.entry(chat.clone()).or_insert(now);
        idle >= HIDDEN_IDLE && now.saturating_duration_since(*hidden) >= HIDDEN_IDLE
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

    pub fn is_idle_release_stopped(&self) -> bool {
        self.idle_release.is_stopped()
    }

    pub fn release_idle_runtimes(&self, now: Instant) -> Option<usize> {
        let release = &self.idle_release;
        let _sweep = release.sweep.lock().unwrap_or_else(PoisonError::into_inner);
        if release.is_stopped() {
            return None;
        }
        let mut parked = 0;
        for (index, owner, idle_since) in self.idle_runtimes_due(now) {
            if release.is_stopped() {
                break;
            }
            let deadline = explicit_close_deadline();
            parked += usize::from(self.park_idle_lane(index, &owner, idle_since, now, deadline));
        }
        Some(parked)
    }

    pub(in crate::service) fn idle_runtimes_due(
        &self,
        now: Instant,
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
                view.due(&active.tree.chat_id, idle_since, now).then_some((
                    index,
                    active.tree,
                    idle_since,
                ))
            })
            .collect()
    }

    pub(in crate::service) fn park_idle_lane(
        &self,
        index: usize,
        owner: &RuntimeOwner,
        idle_since: Instant,
        now: Instant,
        deadline: Instant,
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
                .due(&owner.chat_id, idle_since, now)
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

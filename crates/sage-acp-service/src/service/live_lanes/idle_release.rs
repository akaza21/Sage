use sage_core::sync::lock;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use sage_acp_protocol::{contract::SageChatId, scheduler::RuntimeOwner};

use super::{AcpService, explicit_close_deadline};
use crate::service::background_terminals::TerminalsError;

const HIDDEN_IDLE: Duration = Duration::from_secs(2 * 60);
const SHOWN_IDLE: Duration = Duration::from_secs(5 * 60);
const PRESSURE_HIDDEN_IDLE: Duration = Duration::from_secs(30);
const PRESSURE_SHOWN_IDLE: Duration = Duration::from_secs(3 * 60);
const MAX_TRACKED_RELEASED_OWNERS: usize = 64;
const MAX_LEFT_SHOWN_ENTRIES: usize = 128;

/// Lightweight read-only resource snapshot of `AcpService` for leak/soak verification (`#1385`, `#1437`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AcpResourceStats {
    pub live_lanes: usize,
    pub total_lanes: usize,
    pub lanes_in_recovery: usize,
    pub installed_slot_mcp_listeners: usize,
    pub active_mcp_listeners: usize,
    pub active_mcp_connections: usize,
    pub pending_browser_permissions: usize,
    pub active_terminal_sessions: usize,
    pub terminal_buffered_bytes: usize,
    pub active_quota_probes: usize,
    pub active_model_probes: usize,
    pub idle_parks_total: u64,
    pub protected_skips_total: u64,
}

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
    released: Mutex<VecDeque<RuntimeOwner>>,
    idle_parks_total: AtomicU64,
    protected_skips_total: AtomicU64,
}

type OwnerKey = (String, String, String, u64);

fn owner_key(owner: &RuntimeOwner) -> OwnerKey {
    (
        owner.project_id.as_str().to_owned(),
        owner.chat_id.as_str().to_owned(),
        owner.session_id.as_str().to_owned(),
        owner.runtime_epoch.get(),
    )
}

#[derive(Debug, Default)]
struct View {
    shown: Option<HashSet<SageChatId>>,
    left_shown_at: HashMap<SageChatId, Instant>,
    hidden_since: HashMap<OwnerKey, Instant>,
}

impl View {
    fn due_with(
        &mut self,
        owner: &RuntimeOwner,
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
        if shown.contains(&owner.chat_id) {
            return false;
        }
        let left_at = self.left_shown_at.get(&owner.chat_id).copied();
        let initial_hidden = match left_at {
            Some(left) if left >= idle_since => left,
            _ => now,
        };
        let hidden = self
            .hidden_since
            .entry(owner_key(owner))
            .or_insert(initial_hidden);
        idle >= limits.hidden && now.saturating_duration_since(*hidden) >= limits.hidden
    }
}

impl IdleRelease {
    pub(crate) fn stop(&self) {
        self.stopped.store(true, Ordering::Release);
        drop(lock(&self.sweep));
    }

    pub(crate) fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::Acquire)
    }

    pub(crate) fn note_owner_activated(&self, owner: &RuntimeOwner) {
        let mut view = lock(&self.view);
        view.hidden_since.remove(&owner_key(owner));
        view.left_shown_at.remove(&owner.chat_id);
        let mut released = lock(&self.released);
        released.retain(|entry| entry != owner);
    }

    fn already_released(&self, owner: &RuntimeOwner) -> bool {
        lock(&self.released).iter().any(|entry| entry == owner)
    }

    fn record_released(&self, owner: &RuntimeOwner) {
        let mut released = lock(&self.released);
        if released.iter().any(|entry| entry == owner) {
            return;
        }
        if released.len() >= MAX_TRACKED_RELEASED_OWNERS {
            released.pop_front();
        }
        released.push_back(owner.clone());
        self.idle_parks_total.fetch_add(1, Ordering::AcqRel);
    }

    fn record_protected_skip(&self) {
        self.protected_skips_total.fetch_add(1, Ordering::AcqRel);
    }
}

impl AcpService {
    /// Returns a lightweight read-only snapshot of active lanes, MCP listeners/connections,
    /// terminals, probes, and idle release counters (`#1385`, `#1437`).
    pub fn resource_stats(&self) -> AcpResourceStats {
        let transport = crate::mcp_tcp::mcp_transport_stats();
        let (active_terminal_sessions, terminal_buffered_bytes) = self.terminal_resource_counts();
        let lanes_in_recovery = self.lanes.iter().filter(|lane| lane.has_recovery()).count();
        let installed_slot_mcp_listeners = self
            .lanes
            .iter()
            .map(|lane| lane.runtime.installed_mcp_listener_count())
            .sum();
        let pending_browser_permissions = lock(&self.browser_permissions).len();
        AcpResourceStats {
            live_lanes: self.live_runtime_count(),
            total_lanes: self.lanes.len(),
            lanes_in_recovery,
            installed_slot_mcp_listeners,
            active_mcp_listeners: transport.active_listeners,
            active_mcp_connections: transport.active_connections,
            pending_browser_permissions,
            active_terminal_sessions,
            terminal_buffered_bytes,
            active_quota_probes: self.quota_probes.stats().active_flights,
            active_model_probes: self.registry.model_probe_stats().active_flights,
            idle_parks_total: self.idle_release.idle_parks_total.load(Ordering::Acquire),
            protected_skips_total: self
                .idle_release
                .protected_skips_total
                .load(Ordering::Acquire),
        }
    }

    pub fn set_shown_chats(&self, chats: impl IntoIterator<Item = SageChatId>) {
        let now = Instant::now();
        let shown: HashSet<SageChatId> = chats.into_iter().collect();
        sage_acp_core::visibility::set_shown_chat_ids(
            shown.iter().map(|id| id.as_str().to_owned()),
        );
        let mut view = lock(&self.idle_release.view);
        for left in view.shown.take().unwrap_or_default() {
            if !shown.contains(&left) {
                view.left_shown_at.entry(left).or_insert(now);
            }
        }
        view.left_shown_at.retain(|key, _| !shown.contains(key));
        while view.left_shown_at.len() > MAX_LEFT_SHOWN_ENTRIES {
            if let Some(oldest) = view
                .left_shown_at
                .iter()
                .min_by_key(|(_, ts)| *ts)
                .map(|(k, _)| k.clone())
            {
                view.left_shown_at.remove(&oldest);
            } else {
                break;
            }
        }
        view.hidden_since
            .retain(|(_, chat_id, _, _), _| !shown.iter().any(|s| s.as_str() == chat_id));
        view.shown = Some(shown);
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
        let _sweep = lock(&release.sweep);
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
        let _ = self.reap_exited_terminals();
        Some(parked)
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
        let mut view = lock(&self.idle_release.view);
        view.hidden_since.retain(|key, _| {
            active.iter().flatten().any(|active| {
                active.tree.project_id.as_str() == key.0
                    && active.tree.chat_id.as_str() == key.1
                    && active.tree.session_id.as_str() == key.2
                    && active.tree.runtime_epoch.get() == key.3
            })
        });
        active
            .into_iter()
            .enumerate()
            .filter_map(|(index, active)| {
                let active = active?;
                let idle_since = active.idle_since?;
                let is_due = view.due_with(&active.tree, idle_since, now, limits)
                    || self.is_archived(&active.tree);
                is_due.then_some((index, active.tree, idle_since))
            })
            .collect()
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
        if self.idle_release.already_released(owner) {
            return false;
        }
        let lane = &self.lanes[index];
        let Some(_claim) = lane.claim() else {
            return false;
        };
        let unchanged = lane.scheduler.active().is_some_and(|active| {
            !active.turn_reserved && &active.tree == owner && active.idle_since == Some(idle_since)
        });
        if !unchanged {
            self.idle_release.record_protected_skip();
            return false;
        }
        // Re-check all pending work AFTER acquiring `lane.claim()` to close the TOCTOU window.
        if self.has_pending_work(owner) {
            self.idle_release.record_protected_skip();
            return false;
        }
        let archived = self.is_archived(owner);
        let controls_settled = lane
            .runtime
            .for_owner(owner)
            .is_ok_and(|host| host.controls_settled());
        if !controls_settled {
            self.idle_release.record_protected_skip();
            return false;
        }
        let still_due = || {
            self.parks_resumably(index)
                && lock(&self.idle_release.view).due_with(owner, idle_since, now, limits)
        };
        if !(archived || still_due()) {
            self.idle_release.record_protected_skip();
            return false;
        }
        self.lane_at(index).park_or_reclaim(deadline);
        let released = !lane.has_recovery()
            && lane
                .scheduler
                .active()
                .is_none_or(|active| &active.tree != owner);
        if released {
            self.idle_release.record_released(owner);
            lock(&self.idle_release.view)
                .hidden_since
                .remove(&owner_key(owner));
        } else {
            tracing::warn!("an idle Chat's runtime park did not settle");
        }
        released
    }

    fn is_archived(&self, owner: &RuntimeOwner) -> bool {
        sage_workbench_store::is_in_archived_thread(&self.database, owner.chat_id.as_str())
            .unwrap_or(false)
    }

    /// Returns `true` if `owner` has any in-flight turn, pending approval/tool request, pending
    /// browser permission, durable queued prompt, or running/recovering background work.
    pub(super) fn has_pending_work(&self, owner: &RuntimeOwner) -> bool {
        if self.has_pending_browser_permission(owner) {
            return true;
        }
        match sage_acp_store::latest_active_turn_for_chat(
            &self.database,
            owner.project_id.as_str(),
            owner.chat_id.as_str(),
        ) {
            Ok(Some((_, session_id, _, _))) if session_id == owner.session_id.as_str() => {
                return true;
            }
            Ok(_) => {}
            Err(_) => return true,
        }
        match sage_acp_store::load_open_requests(&self.database) {
            Ok(requests) => {
                if requests.iter().any(|req| {
                    !req.outlives_its_turn()
                        && req.item.project_id == owner.project_id
                        && req.item.chat_id == owner.chat_id
                        && req.item.session_id == owner.session_id
                }) {
                    return true;
                }
            }
            Err(_) => return true,
        }
        if crate::chat_queue::has_pending_queued_prompts(
            &self.database,
            owner.project_id.as_str(),
            owner.chat_id.as_str(),
        ) {
            return true;
        }
        self.runs_background_work(owner)
    }

    fn has_pending_browser_permission(&self, owner: &RuntimeOwner) -> bool {
        lock(&self.browser_permissions)
            .values()
            .any(|pending| pending.owner.owner == *owner)
    }

    pub(super) fn runs_background_work(&self, owner: &RuntimeOwner) -> bool {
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

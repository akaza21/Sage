//! Single lifecycle owner for standard in-app browser tabs (`BP-0`, `d2`).
//!
//! No visible tab limit: tabs stay `Awake` only while `Visible` or `PlayingAudio` (unmuted),
//! freeze (screencast stopped, worker parked; never a CDP lifecycle freeze, `PR03-LIVE-D1`) after
//! `freeze_after` (2 s), and
//! unload via LRU past `max_frozen_tabs` (8), `unload_after_frozen` (30 min), or `max_memory_bytes`
//! (1.5 GiB). Every state transition flows through `BrowserTabLifecycle`.

mod keep_alive;
mod stats;
pub use keep_alive::{KeepAliveRule, KeepAliveTabRef};
pub use stats::BrowserLifecycleStats;

use std::collections::HashMap;
use std::time::{Duration, Instant};

/// Hidden safety ceiling per chat (not a user-facing quota; protects OS handles).
pub const MAX_BROWSER_TABS_PER_CHAT: usize = 100;
pub(crate) const MAX_BROWSER_TABS: usize = 512;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BrowserTabState {
    #[default]
    Unloaded,
    Waking,
    Awake,
    Frozen,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AwakeReason {
    Visible,
    PlayingAudio,
    ActiveDownload,
    Automation,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BrowserLifecyclePolicy {
    pub freeze_after: Duration,
    pub unload_after_frozen: Duration,
    pub max_frozen_tabs: usize,
    pub max_memory_bytes: u64,
    pub hover_prethaw_delay: Duration,
}

impl Default for BrowserLifecyclePolicy {
    fn default() -> Self {
        Self {
            freeze_after: Duration::from_secs(2),
            unload_after_frozen: Duration::from_secs(30 * 60),
            max_frozen_tabs: 8,
            max_memory_bytes: 1_536 * 1024 * 1024,
            hover_prethaw_delay: Duration::from_millis(500),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LifecycleAction {
    Wake { id: u64, from_frozen: bool },
    Freeze(u64),
    Unload(u64),
    PreThaw(u64),
}

#[derive(Debug, Clone, Default)]
pub(super) struct TabSlot {
    pub(super) state: BrowserTabState,
    visible: bool,
    audible: bool,
    muted: bool,
    pub(super) active_downloads: bool,
    pub(super) automation_active: bool,
    pub(super) keep_alive: bool,
    hidden_since: Option<Instant>,
    frozen_since: Option<Instant>,
    pre_thawed: bool,
    last_used_seq: u64,
}

impl TabSlot {
    fn is_playing_unmuted(&self) -> bool {
        self.audible && !self.muted
    }

    fn has_awake_reason(&self) -> bool {
        self.visible || self.is_playing_unmuted() || self.active_downloads || self.automation_active
    }

    fn sync_freeze_timer(&mut self, now: Instant) {
        if self.has_awake_reason() {
            self.hidden_since = None;
        } else {
            self.hidden_since.get_or_insert(now);
        }
    }
}

/// Deterministic single owner of browser tab lifecycle transitions (`Awake`/`Frozen`/`Unloaded`/`Waking`).
#[derive(Debug, Clone, Default)]
pub struct BrowserTabLifecycle {
    pub(super) policy: BrowserLifecyclePolicy,
    pub(super) tabs: HashMap<u64, TabSlot>,
    use_seq: u64,
    pub(super) transition_count: u64,
    keep_alive: keep_alive::KeepAliveState,
}

impl BrowserTabLifecycle {
    pub fn new(policy: BrowserLifecyclePolicy) -> Self {
        Self {
            policy,
            ..Self::default()
        }
    }

    pub const fn policy(&self) -> BrowserLifecyclePolicy {
        self.policy
    }

    pub const fn transition_count(&self) -> u64 {
        self.transition_count
    }

    pub fn state(&self, id: u64) -> BrowserTabState {
        self.tabs
            .get(&id)
            .map_or(BrowserTabState::Unloaded, |t| t.state)
    }

    pub fn awake_reasons(&self, id: u64) -> Vec<AwakeReason> {
        let Some(slot) = self.tabs.get(&id) else {
            return Vec::new();
        };
        let mut reasons = Vec::with_capacity(4);
        if slot.visible {
            reasons.push(AwakeReason::Visible);
        }
        if slot.is_playing_unmuted() {
            reasons.push(AwakeReason::PlayingAudio);
        }
        if slot.active_downloads {
            reasons.push(AwakeReason::ActiveDownload);
        }
        if slot.automation_active {
            reasons.push(AwakeReason::Automation);
        }
        reasons
    }

    pub fn frozen_count(&self) -> usize {
        self.tabs
            .values()
            .filter(|t| t.state == BrowserTabState::Frozen)
            .count()
    }

    pub fn register(&mut self, id: u64, initial: BrowserTabState) {
        self.tabs.entry(id).or_insert_with(|| {
            self.use_seq = self.use_seq.wrapping_add(1);
            TabSlot {
                state: initial,
                last_used_seq: self.use_seq,
                ..TabSlot::default()
            }
        });
    }

    pub fn retain_ids(&mut self, keep: &std::collections::HashSet<u64>) {
        self.tabs.retain(|id, _| keep.contains(id));
    }

    pub fn remove(&mut self, id: u64) {
        self.tabs.remove(&id);
    }

    pub fn is_keep_alive(&self, id: u64) -> bool {
        self.tabs.get(&id).is_some_and(|t| t.keep_alive)
    }

    pub fn begin_keep_alive_refresh(&mut self, rev: u64, projects: &[Option<String>]) -> bool {
        self.keep_alive.begin_refresh(rev, projects)
    }

    pub fn apply_keep_alive_rules(&mut self, rev: u64, rules: Vec<KeepAliveRule>) {
        self.keep_alive.apply(rev, rules);
    }

    pub fn resolve_keep_alive_tabs(&mut self, tabs: &[KeepAliveTabRef<'_>]) {
        self.resolve_keep_alive_tabs_with_pinned(tabs, &[]);
    }

    pub fn resolve_keep_alive_tabs_with_pinned(
        &mut self,
        tabs: &[KeepAliveTabRef<'_>],
        pinned_tab_apps: &[(u64, &str)],
    ) {
        let seqs: HashMap<u64, u64> = self
            .tabs
            .iter()
            .map(|(&id, s)| (id, s.last_used_seq))
            .collect();
        let claimed = self.keep_alive.resolve(tabs, pinned_tab_apps, &seqs);
        for (&id, slot) in &mut self.tabs {
            slot.keep_alive = claimed.contains(&id);
        }
    }

    fn set_state(&mut self, id: u64, next: BrowserTabState) {
        if let Some(slot) = self.tabs.get_mut(&id)
            && slot.state != next
        {
            slot.state = next;
            self.transition_count = self.transition_count.saturating_add(1);
        }
    }

    /// Reconciles visibility across all known tabs and returns immediate wake actions.
    pub fn set_visible_tab(
        &mut self,
        active_visible_id: Option<u64>,
        now: Instant,
    ) -> Vec<LifecycleAction> {
        let mut actions = Vec::new();
        if let Some(id) = active_visible_id {
            self.register(id, BrowserTabState::Unloaded);
        }
        let ids: Vec<u64> = self.tabs.keys().copied().collect();
        for id in ids {
            let Some(slot) = self.tabs.get_mut(&id) else {
                continue;
            };
            let is_visible = Some(id) == active_visible_id;
            let was_visible = std::mem::replace(&mut slot.visible, is_visible);
            if !is_visible {
                if slot.state == BrowserTabState::Awake && !slot.has_awake_reason() {
                    slot.hidden_since.get_or_insert(now);
                }
                continue;
            }
            self.use_seq = self.use_seq.wrapping_add(1);
            slot.last_used_seq = self.use_seq;
            slot.hidden_since = None;
            slot.frozen_since = None;
            let from_frozen = slot.state == BrowserTabState::Frozen;
            if from_frozen || (slot.state == BrowserTabState::Unloaded && !was_visible) {
                self.set_state(id, BrowserTabState::Waking);
                actions.push(LifecycleAction::Wake { id, from_frozen });
            }
        }
        actions
    }

    /// Marks a waking or newly-mounted tab as `Awake`.
    pub fn mark_awake(&mut self, id: u64, now: Instant) {
        self.register(id, BrowserTabState::Unloaded);
        self.set_state(id, BrowserTabState::Awake);
        if let Some(slot) = self.tabs.get_mut(&id) {
            slot.frozen_since = None;
            slot.pre_thawed = false;
            slot.sync_freeze_timer(now);
        }
    }

    /// Forces a tab back to `Unloaded` (for example after idle eviction or worker crash).
    pub fn mark_unloaded(&mut self, id: u64) {
        self.unload(id);
        if let Some(slot) = self.tabs.get_mut(&id) {
            slot.audible = false;
            slot.pre_thawed = false;
        }
    }

    fn unload(&mut self, id: u64) {
        self.set_state(id, BrowserTabState::Unloaded);
        if let Some(slot) = self.tabs.get_mut(&id) {
            slot.frozen_since = None;
            slot.hidden_since = None;
        }
    }

    fn ids_where(&self, matches: impl Fn(&TabSlot) -> bool) -> Vec<u64> {
        let found = self.tabs.iter().filter(|(_, slot)| matches(slot));
        let mut ids: Vec<u64> = found.map(|(&id, _)| id).collect();
        ids.sort_unstable();
        ids
    }

    /// Updates a tab's audio/mute state; hidden tabs playing unmuted audio stay `Awake` and arm
    /// the 2 s freeze timer as soon as audio pauses or the tab is muted.
    pub fn set_audio_state(&mut self, id: u64, audible: bool, muted: bool, now: Instant) {
        let Some(slot) = self.tabs.get_mut(&id) else {
            return;
        };
        slot.audible = audible;
        slot.muted = muted;
        if slot.state == BrowserTabState::Awake {
            slot.sync_freeze_timer(now);
        }
    }

    /// Protects hidden tabs with active downloads or active CDP browser automation from freezing
    /// or eviction, arming the freeze timer immediately once both clear (`#1439`).
    pub fn set_activity_protections(
        &mut self,
        id: u64,
        active_downloads: bool,
        automation_active: bool,
        now: Instant,
    ) {
        let Some(slot) = self.tabs.get_mut(&id) else {
            return;
        };
        slot.active_downloads = active_downloads;
        slot.automation_active = automation_active;
        if slot.state == BrowserTabState::Awake {
            slot.sync_freeze_timer(now);
        }
    }

    /// Pre-thaws ONLY a `Frozen` tab after the 500 ms hover rest delay.
    /// Never wakes an `Unloaded` tab on hover (`d2` invariant).
    pub fn on_hover_rest(&mut self, id: u64) -> Option<LifecycleAction> {
        let slot = self.tabs.get_mut(&id)?;
        if slot.state == BrowserTabState::Frozen {
            slot.pre_thawed = true;
            Some(LifecycleAction::PreThaw(id))
        } else {
            None
        }
    }

    /// Re-freezes a tab that was pre-thawed on hover when the pointer leaves without selecting it
    /// (`W7`/`P2-5`).
    pub fn on_hover_leave(&mut self, id: u64) -> Option<LifecycleAction> {
        let slot = self.tabs.get_mut(&id)?;
        if slot.state == BrowserTabState::Frozen && slot.pre_thawed {
            slot.pre_thawed = false;
            Some(LifecycleAction::Freeze(id))
        } else {
            None
        }
    }

    /// Advances freeze, 30-min unload, LRU-8 frozen cap, and 1.5 GiB non-double-counted
    /// memory-cap eviction (defaults unchanged per `#1449`).
    pub fn tick(&mut self, now: Instant, total_memory_bytes: u64) -> Vec<LifecycleAction> {
        let mut actions = Vec::new();
        let passed = |since: Option<Instant>, limit: Duration| {
            since.is_some_and(|since| now.saturating_duration_since(since) >= limit)
        };
        let to_freeze = self.ids_where(|slot| {
            slot.state == BrowserTabState::Awake
                && !slot.has_awake_reason()
                && passed(slot.hidden_since, self.policy.freeze_after)
        });
        for id in to_freeze {
            self.set_state(id, BrowserTabState::Frozen);
            if let Some(slot) = self.tabs.get_mut(&id) {
                slot.frozen_since = Some(now);
            }
            actions.push(LifecycleAction::Freeze(id));
        }

        let to_unload = self.ids_where(|slot| {
            slot.state == BrowserTabState::Frozen
                && !slot.keep_alive
                && passed(slot.frozen_since, self.policy.unload_after_frozen)
        });
        for id in to_unload {
            self.unload(id);
            actions.push(LifecycleAction::Unload(id));
        }

        let over_mem = total_memory_bytes > self.policy.max_memory_bytes;
        let frozen = self
            .tabs
            .iter()
            .filter(|(_, slot)| slot.state == BrowserTabState::Frozen);
        let mut frozen_lru: Vec<(bool, u64, u64)> = frozen
            .map(|(&id, slot)| (slot.keep_alive, slot.last_used_seq, id))
            .collect();
        frozen_lru.sort_unstable();
        let normal_n = frozen_lru.iter().filter(|(ka, _, _)| !*ka).count();
        let excess = frozen_lru
            .len()
            .saturating_sub(self.policy.max_frozen_tabs)
            .min(normal_n);
        let evict_n = if over_mem {
            excess.max(1).min(frozen_lru.len())
        } else {
            excess
        };
        for (_, _, id) in frozen_lru.into_iter().take(evict_n) {
            self.unload(id);
            actions.push(LifecycleAction::Unload(id));
        }
        actions
    }

    /// Earliest next deadline at which `tick` will have work to do (for timer scheduling).
    pub fn next_deadline(&self) -> Option<Instant> {
        let deadline = |slot: &TabSlot| match slot.state {
            BrowserTabState::Awake if !slot.has_awake_reason() => {
                slot.hidden_since.map(|t| t + self.policy.freeze_after)
            }
            BrowserTabState::Frozen if !slot.keep_alive => slot
                .frozen_since
                .map(|t| t + self.policy.unload_after_frozen),
            _ => None,
        };
        self.tabs.values().filter_map(deadline).min()
    }
}

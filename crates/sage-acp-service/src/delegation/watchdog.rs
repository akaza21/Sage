use std::collections::{BTreeMap, HashMap};
use std::time::Duration;

use tokio::time::Instant;

pub const STALL_NOTICE_SECS: u64 = 120;
pub const MODEL_TIMEOUT_SECS: u64 = 600;
pub const TOOL_TIMEOUT_SECS: u64 = 1_800;
pub const PROGRESS_FLUSH_INTERVAL_SECS: u64 = 15;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatchdogActionKind {
    MarkStalled,
    Timeout,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WatchdogAction {
    pub project_id: String,
    pub child_chat_id: String,
    pub kind: WatchdogActionKind,
}

#[derive(Debug, Clone)]
struct TrackedChild {
    project_id: String,
    last_progress: Instant,
    last_flushed: Instant,
    paused: bool,
    waiting_tool: bool,
    stalled: bool,
    next_deadline: Option<Instant>,
    next_kind: Option<WatchdogActionKind>,
}

#[derive(Debug, Default)]
pub struct WatchdogTracker {
    entries: HashMap<String, TrackedChild>,
    deadlines: BTreeMap<(Instant, String), WatchdogActionKind>,
}

impl WatchdogTracker {
    pub fn track_running(
        &mut self,
        project_id: &str,
        child_chat_id: &str,
        waiting_tool: bool,
        now: Instant,
    ) {
        self.clear_deadline(child_chat_id);
        let entry = self
            .entries
            .entry(child_chat_id.to_owned())
            .or_insert_with(|| TrackedChild {
                project_id: project_id.to_owned(),
                last_progress: now,
                last_flushed: now,
                paused: false,
                waiting_tool,
                stalled: false,
                next_deadline: None,
                next_kind: None,
            });
        entry.project_id = project_id.to_owned();
        entry.paused = false;
        entry.waiting_tool = waiting_tool;
        entry.stalled = false;
        entry.last_progress = now;
        self.schedule_next(child_chat_id);
    }

    /// Hardening H2: records progress in memory and returns `true` only when
    /// the throttled >= 15 s SQLite flush interval has elapsed.
    pub fn record_progress(
        &mut self,
        project_id: &str,
        child_chat_id: &str,
        waiting_tool: bool,
        now: Instant,
    ) -> bool {
        let should_flush = match self.entries.get_mut(child_chat_id) {
            Some(entry) => {
                entry.last_progress = now;
                entry.waiting_tool = waiting_tool;
                entry.stalled = false;
                entry.paused = false;
                let flush = now.saturating_duration_since(entry.last_flushed)
                    >= Duration::from_secs(PROGRESS_FLUSH_INTERVAL_SECS);
                if flush {
                    entry.last_flushed = now;
                }
                flush
            }
            None => {
                self.entries.insert(
                    child_chat_id.to_owned(),
                    TrackedChild {
                        project_id: project_id.to_owned(),
                        last_progress: now,
                        last_flushed: now,
                        paused: false,
                        waiting_tool,
                        stalled: false,
                        next_deadline: None,
                        next_kind: None,
                    },
                );
                false
            }
        };
        self.clear_deadline(child_chat_id);
        self.schedule_next(child_chat_id);
        should_flush
    }

    pub fn pause_waiting(&mut self, child_chat_id: &str) {
        self.clear_deadline(child_chat_id);
        if let Some(entry) = self.entries.get_mut(child_chat_id) {
            entry.paused = true;
            entry.stalled = false;
        }
    }

    pub fn remove(&mut self, child_chat_id: &str) {
        self.clear_deadline(child_chat_id);
        self.entries.remove(child_chat_id);
    }

    pub fn is_stalled(&self, child_chat_id: &str) -> bool {
        self.entries.get(child_chat_id).is_some_and(|e| e.stalled)
    }

    pub fn next_deadline(&self) -> Option<Instant> {
        self.deadlines.keys().next().map(|(instant, _)| *instant)
    }

    pub fn poll_expired(&mut self, now: Instant) -> Vec<WatchdogAction> {
        self.poll_expired_with_state(now, |_, _| None)
    }

    /// Polls expired deadlines while refreshing each child's live `waiting_tool`
    /// state from durable storage before scheduling or firing timeouts so a
    /// throttled progress event can never lose a `running <-> waitingTool` budget
    /// transition (R1 / Hardening H2).
    pub fn poll_expired_with_state(
        &mut self,
        now: Instant,
        mut resolve_waiting_tool: impl FnMut(&str, &str) -> Option<bool>,
    ) -> Vec<WatchdogAction> {
        let mut actions = Vec::new();
        while let Some(((when, _), _)) = self.deadlines.first_key_value() {
            if *when > now {
                break;
            }
            let Some(((_, child_id), kind)) = self.deadlines.pop_first() else {
                break;
            };
            let Some(entry) = self.entries.get_mut(&child_id) else {
                continue;
            };
            entry.next_deadline = None;
            entry.next_kind = None;
            if entry.paused {
                continue;
            }
            let project_id = entry.project_id.clone();
            if let Some(live_waiting_tool) = resolve_waiting_tool(&project_id, &child_id) {
                entry.waiting_tool = live_waiting_tool;
            }
            match kind {
                WatchdogActionKind::MarkStalled => {
                    entry.stalled = true;
                    actions.push(WatchdogAction {
                        project_id,
                        child_chat_id: child_id.clone(),
                        kind,
                    });
                    self.schedule_next(&child_id);
                }
                WatchdogActionKind::Timeout => {
                    let budget = if entry.waiting_tool {
                        TOOL_TIMEOUT_SECS
                    } else {
                        MODEL_TIMEOUT_SECS
                    };
                    if now < entry.last_progress + Duration::from_secs(budget) {
                        self.schedule_next(&child_id);
                        continue;
                    }
                    self.entries.remove(&child_id);
                    actions.push(WatchdogAction {
                        project_id,
                        child_chat_id: child_id,
                        kind,
                    });
                }
            }
        }
        actions
    }

    fn clear_deadline(&mut self, child_chat_id: &str) {
        if let Some(entry) = self.entries.get_mut(child_chat_id)
            && let Some(prev) = entry.next_deadline.take()
        {
            entry.next_kind = None;
            self.deadlines.remove(&(prev, child_chat_id.to_owned()));
        }
    }

    fn schedule_next(&mut self, child_chat_id: &str) {
        let Some(entry) = self.entries.get_mut(child_chat_id) else {
            return;
        };
        if entry.paused {
            return;
        }
        let (when, kind) = if !entry.stalled {
            (
                entry.last_progress + Duration::from_secs(STALL_NOTICE_SECS),
                WatchdogActionKind::MarkStalled,
            )
        } else {
            let budget = if entry.waiting_tool {
                TOOL_TIMEOUT_SECS
            } else {
                MODEL_TIMEOUT_SECS
            };
            (
                entry.last_progress + Duration::from_secs(budget),
                WatchdogActionKind::Timeout,
            )
        };
        entry.next_deadline = Some(when);
        entry.next_kind = Some(kind);
        self.deadlines
            .insert((when, child_chat_id.to_owned()), kind);
    }
}

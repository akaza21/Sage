use std::collections::HashMap;
use std::time::Duration;

use tokio::time::Instant;

const STALL_NOTICE: Duration = Duration::from_secs(120);
const MODEL_TIMEOUT: Duration = Duration::from_secs(600);
const TOOL_TIMEOUT: Duration = Duration::from_secs(1_800);
const PROGRESS_FLUSH_INTERVAL: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Overdue {
    Stalled,
    TimedOut,
}

#[derive(Debug)]
struct TrackedChild {
    project_id: String,
    last_progress: Instant,
    last_flushed: Instant,
    paused: bool,
    waiting_tool: bool,
    stalled: bool,
}

#[derive(Debug, Default)]
pub(super) struct WatchdogTracker(HashMap<String, TrackedChild>);

impl TrackedChild {
    fn deadline(&self) -> Option<Instant> {
        let budget = match (self.stalled, self.waiting_tool) {
            (false, _) => STALL_NOTICE,
            (true, false) => MODEL_TIMEOUT,
            (true, true) => TOOL_TIMEOUT,
        };
        (!self.paused).then(|| self.last_progress + budget)
    }
}

impl WatchdogTracker {
    /// Hardening H2: records progress in memory and returns `true` only when
    /// the throttled >= 15 s SQLite flush interval has elapsed.
    pub(super) fn record_progress(
        &mut self,
        project: &str,
        child: &str,
        waiting_tool: bool,
        now: Instant,
    ) -> bool {
        let last_flushed = self.0.get(child).map_or(now, |known| known.last_flushed);
        let flush = now.saturating_duration_since(last_flushed) >= PROGRESS_FLUSH_INTERVAL;
        let progress = TrackedChild {
            project_id: project.to_owned(),
            last_progress: now,
            last_flushed: if flush { now } else { last_flushed },
            paused: false,
            waiting_tool,
            stalled: false,
        };
        self.0.insert(child.to_owned(), progress);
        flush
    }

    pub(super) fn pause_waiting(&mut self, child: &str) {
        if let Some(entry) = self.0.get_mut(child) {
            entry.paused = true;
            entry.stalled = false;
        }
    }

    pub(super) fn remove(&mut self, child: &str) {
        self.0.remove(child);
    }

    pub(super) fn next_deadline(&self) -> Option<Instant> {
        self.0.values().filter_map(TrackedChild::deadline).min()
    }

    /// Takes the next overdue child, asking storage first whether it runs a tool now, so a
    /// throttled progress event never costs it the longer budget (R1 / Hardening H2).
    pub(super) fn next_overdue(
        &mut self,
        now: Instant,
        waits_for_tool: impl Fn(&str, &str) -> Option<bool>,
    ) -> Option<(String, String, Overdue)> {
        loop {
            let (_, child) = self
                .0
                .iter()
                .filter_map(|(child, entry)| Some((entry.deadline()?, child)))
                .filter(|(deadline, _)| *deadline <= now)
                .min()?;
            let child = child.clone();
            let entry = self.0.get_mut(&child)?;
            let project = entry.project_id.clone();
            if let Some(waiting_tool) = waits_for_tool(&project, &child) {
                entry.waiting_tool = waiting_tool;
            }
            if !entry.stalled {
                entry.stalled = true;
                return Some((project, child, Overdue::Stalled));
            }
            if entry.deadline().is_some_and(|deadline| deadline <= now) {
                self.0.remove(&child);
                return Some((project, child, Overdue::TimedOut));
            }
        }
    }
}

//! Bounded per-project terminal tab and in-flight spawn registry.

use std::collections::HashMap;

use sage_acp_protocol::contract::ProjectGeneration;
use sage_terminal::TerminalScope;

use super::authority::TerminalProjectAuthority;

pub const MAX_TERMINAL_TABS: usize = 8;
pub const MAX_TERMINALS_PER_PROJECT: usize = 4;
/// Idle background terminals from inactive projects are automatically reaped after 10 minutes.
pub const IDLE_BACKGROUND_REAP_MS: u64 = 10 * 60 * 1000;
/// When the global cap is hit, a background terminal idle for at least 30 seconds is evicted.
pub const CAPACITY_IDLE_EVICT_MS: u64 = 30 * 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalCapacityError {
    PerProjectLimit,
    GlobalLimit,
}

impl TerminalCapacityError {
    pub const fn message(self) -> &'static str {
        match self {
            Self::PerProjectLimit => {
                "Maximum 4 terminals per project reached. Close a tab to open another."
            }
            Self::GlobalLimit => {
                "Maximum 8 open terminals reached across projects. Close a tab or use the other-projects menu."
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingSpawn {
    pub tab_id: usize,
    pub project_id: String,
    pub generation: ProjectGeneration,
    pub queued_command: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveTabSlot {
    pub tab_id: usize,
    pub project_id: String,
    pub generation: ProjectGeneration,
    pub last_activity_ms: u64,
    pub ended: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompleteSpawnOutcome {
    Attach {
        tab_id: usize,
        project_id: String,
        generation: ProjectGeneration,
        queued_command: Option<String>,
    },
    Terminate,
}

/// Pure-Rust per-project terminal tab and in-flight spawn registry.
#[derive(Debug, Default)]
pub struct TerminalTabRegistry {
    live_tabs: Vec<LiveTabSlot>,
    pending_spawns: Vec<PendingSpawn>,
    active_tab_by_project: HashMap<String, usize>,
    next_tab_id: usize,
}

impl TerminalTabRegistry {
    pub fn new() -> Self {
        Self {
            live_tabs: Vec::new(),
            pending_spawns: Vec::new(),
            active_tab_by_project: HashMap::new(),
            next_tab_id: 1,
        }
    }

    pub fn total_count(&self) -> usize {
        self.live_tabs.len() + self.pending_spawns.len()
    }

    pub fn project_count(&self, project_id: &str) -> usize {
        let live = self
            .live_tabs
            .iter()
            .filter(|t| t.project_id == project_id)
            .count();
        let pending = self
            .pending_spawns
            .iter()
            .filter(|p| p.project_id == project_id)
            .count();
        live + pending
    }

    pub fn has_pending_for(&self, project_id: &str) -> bool {
        self.pending_spawns
            .iter()
            .any(|p| p.project_id == project_id)
    }

    pub fn can_spawn_for(&self, project_id: &str) -> Result<(), TerminalCapacityError> {
        if self.total_count() >= MAX_TERMINAL_TABS {
            return Err(TerminalCapacityError::GlobalLimit);
        }
        if self.project_count(project_id) >= MAX_TERMINALS_PER_PROJECT {
            return Err(TerminalCapacityError::PerProjectLimit);
        }
        Ok(())
    }

    pub fn begin_spawn(
        &mut self,
        scope: &TerminalScope,
        queued_command: Option<String>,
    ) -> Result<PendingSpawn, TerminalCapacityError> {
        let project_id = scope.project.as_str().to_owned();
        self.can_spawn_for(&project_id)?;
        let tab_id = self.next_tab_id;
        self.next_tab_id = self.next_tab_id.saturating_add(1);
        let pending = PendingSpawn {
            tab_id,
            project_id: project_id.clone(),
            generation: scope.generation,
            queued_command,
        };
        self.pending_spawns.push(pending.clone());
        self.active_tab_by_project.insert(project_id, tab_id);
        Ok(pending)
    }

    /// Resolves a finished spawn. If the tab was closed or its project authority
    /// was revoked/bumped while spawning was in flight, returns `Terminate`.
    pub fn complete_spawn(
        &mut self,
        tab_id: usize,
        scope: &TerminalScope,
        authority: &TerminalProjectAuthority,
    ) -> CompleteSpawnOutcome {
        let Some(pos) = self.pending_spawns.iter().position(|p| p.tab_id == tab_id) else {
            return CompleteSpawnOutcome::Terminate;
        };
        let pending = self.pending_spawns.remove(pos);
        if pending.project_id != scope.project.as_str()
            || pending.generation != scope.generation
            || authority
                .authorize(&scope.project, scope.generation)
                .is_err()
        {
            self.repair_active_tab(&pending.project_id, tab_id);
            return CompleteSpawnOutcome::Terminate;
        }
        self.live_tabs.push(LiveTabSlot {
            tab_id,
            project_id: pending.project_id.clone(),
            generation: pending.generation,
            last_activity_ms: 0,
            ended: false,
        });
        self.active_tab_by_project
            .entry(pending.project_id.clone())
            .or_insert(tab_id);
        CompleteSpawnOutcome::Attach {
            tab_id,
            project_id: pending.project_id,
            generation: pending.generation,
            queued_command: pending.queued_command,
        }
    }

    pub fn fail_spawn(&mut self, tab_id: usize) {
        if let Some(pos) = self.pending_spawns.iter().position(|p| p.tab_id == tab_id) {
            let removed = self.pending_spawns.remove(pos);
            self.repair_active_tab(&removed.project_id, tab_id);
        }
    }

    /// Closes a live or pending tab and updates the owning project's active tab.
    pub fn close_tab(&mut self, tab_id: usize) -> Option<String> {
        if let Some(pos) = self.live_tabs.iter().position(|t| t.tab_id == tab_id) {
            let project_id = self.live_tabs.remove(pos).project_id;
            self.repair_active_tab(&project_id, tab_id);
            return Some(project_id);
        }
        if let Some(pos) = self.pending_spawns.iter().position(|p| p.tab_id == tab_id) {
            let project_id = self.pending_spawns.remove(pos).project_id;
            self.repair_active_tab(&project_id, tab_id);
            return Some(project_id);
        }
        None
    }

    pub fn select_tab(&mut self, project_id: &str, tab_id: usize) -> bool {
        let belongs = self
            .live_tabs
            .iter()
            .any(|t| t.tab_id == tab_id && t.project_id == project_id)
            || self
                .pending_spawns
                .iter()
                .any(|p| p.tab_id == tab_id && p.project_id == project_id);
        if belongs {
            self.active_tab_by_project
                .insert(project_id.to_owned(), tab_id);
        }
        belongs
    }

    pub fn active_tab_id(&self, project_id: &str) -> Option<usize> {
        if let Some(&id) = self.active_tab_by_project.get(project_id) {
            let exists = self
                .live_tabs
                .iter()
                .any(|t| t.tab_id == id && t.project_id == project_id)
                || self
                    .pending_spawns
                    .iter()
                    .any(|p| p.tab_id == id && p.project_id == project_id);
            if exists {
                return Some(id);
            }
        }
        self.visible_tab_ids(project_id).first().map(|&(id, _)| id)
    }

    pub fn is_pending(&self, tab_id: usize) -> bool {
        self.pending_spawns.iter().any(|p| p.tab_id == tab_id)
    }

    /// Returns ordered `(tab_id, is_pending)` entries visible for `project_id`.
    pub fn visible_tab_ids(&self, project_id: &str) -> Vec<(usize, bool)> {
        let mut items: Vec<(usize, bool)> = self
            .live_tabs
            .iter()
            .filter(|t| t.project_id == project_id)
            .map(|t| (t.tab_id, false))
            .chain(
                self.pending_spawns
                    .iter()
                    .filter(|p| p.project_id == project_id)
                    .map(|p| (p.tab_id, true)),
            )
            .collect();
        items.sort_by_key(|&(id, _)| id);
        items
    }

    /// Records recent I/O or focus activity on `tab_id` so active background shells are not reaped.
    pub fn record_activity(&mut self, tab_id: usize, now_ms: u64) {
        if let Some(slot) = self.live_tabs.iter_mut().find(|t| t.tab_id == tab_id) {
            slot.last_activity_ms = slot.last_activity_ms.max(now_ms);
        }
    }

    /// Marks `tab_id` as exited so it can be reaped immediately once in the background.
    pub fn mark_ended(&mut self, tab_id: usize) {
        if let Some(slot) = self.live_tabs.iter_mut().find(|t| t.tab_id == tab_id) {
            slot.ended = true;
        }
    }

    /// Refreshes activity timestamps for all tabs belonging to `project_id` (e.g. on project focus).
    pub fn touch_project(&mut self, project_id: &str, now_ms: u64) {
        for slot in &mut self.live_tabs {
            if slot.project_id == project_id {
                slot.last_activity_ms = slot.last_activity_ms.max(now_ms);
            }
        }
    }

    /// Returns ordered `(tab_id, project_id, is_pending, ended)` entries for all projects
    /// other than `active_project_id` so users can inspect and close hidden background terminals.
    pub fn other_project_tabs(&self, active_project_id: &str) -> Vec<(usize, String, bool, bool)> {
        let mut items: Vec<(usize, String, bool, bool)> = self
            .live_tabs
            .iter()
            .filter(|t| t.project_id != active_project_id)
            .map(|t| (t.tab_id, t.project_id.clone(), false, t.ended))
            .chain(
                self.pending_spawns
                    .iter()
                    .filter(|p| p.project_id != active_project_id)
                    .map(|p| (p.tab_id, p.project_id.clone(), true, false)),
            )
            .collect();
        items.sort_by_key(|(id, _, _, _)| *id);
        items
    }

    /// Reaps background-project live tabs that have exited or been idle for at least `idle_after_ms`.
    pub fn reap_idle_background(
        &mut self,
        active_project_id: &str,
        now_ms: u64,
        idle_after_ms: u64,
    ) -> Vec<usize> {
        let mut removed = Vec::new();
        let mut affected_projects = Vec::new();
        self.live_tabs.retain(|t| {
            let is_bg = t.project_id != active_project_id;
            let is_idle = t.ended || now_ms.saturating_sub(t.last_activity_ms) >= idle_after_ms;
            if is_bg && is_idle {
                removed.push(t.tab_id);
                affected_projects.push((t.project_id.clone(), t.tab_id));
                false
            } else {
                true
            }
        });
        for (pid, tid) in affected_projects {
            self.repair_active_tab(&pid, tid);
        }
        removed
    }

    /// When the global cap is full but `active_project_id` is below its per-project cap,
    /// evicts the oldest exited or idle (`>= CAPACITY_IDLE_EVICT_MS`) background-project tab.
    pub fn evict_background_for_capacity(
        &mut self,
        active_project_id: &str,
        now_ms: u64,
    ) -> Option<usize> {
        if self.total_count() < MAX_TERMINAL_TABS
            || self.project_count(active_project_id) >= MAX_TERMINALS_PER_PROJECT
        {
            return None;
        }
        let victim = self
            .live_tabs
            .iter()
            .filter(|t| {
                t.project_id != active_project_id
                    && (t.ended
                        || now_ms.saturating_sub(t.last_activity_ms) >= CAPACITY_IDLE_EVICT_MS)
            })
            .min_by_key(|t| (!t.ended, t.last_activity_ms, t.tab_id))
            .map(|t| t.tab_id)?;
        self.close_tab(victim)?;
        Some(victim)
    }

    /// Reaps all live and pending tabs belonging to `project_id`, returning
    /// the removed live tab IDs. Other projects remain untouched.
    pub fn reap_project(&mut self, project_id: &str) -> Vec<usize> {
        let mut removed_live = Vec::new();
        self.live_tabs.retain(|t| {
            if t.project_id == project_id {
                removed_live.push(t.tab_id);
                false
            } else {
                true
            }
        });
        self.pending_spawns.retain(|p| p.project_id != project_id);
        self.active_tab_by_project.remove(project_id);
        removed_live
    }

    fn repair_active_tab(&mut self, project_id: &str, closed_tab_id: usize) {
        if self.active_tab_by_project.get(project_id) != Some(&closed_tab_id) {
            return;
        }
        let next = self
            .visible_tab_ids(project_id)
            .into_iter()
            .map(|(id, _)| id)
            .rev()
            .find(|&id| id < closed_tab_id)
            .or_else(|| self.visible_tab_ids(project_id).first().map(|&(id, _)| id));
        match next {
            Some(id) => {
                self.active_tab_by_project.insert(project_id.to_owned(), id);
            }
            None => {
                self.active_tab_by_project.remove(project_id);
            }
        }
    }
}

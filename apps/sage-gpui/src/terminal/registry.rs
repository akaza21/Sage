//! Bounded per-project terminal tab and in-flight spawn registry.

use std::collections::HashMap;

use sage_acp_protocol::contract::ProjectGeneration;
use sage_terminal::{INPUT_BYTES, TerminalScope};

use super::authority::TerminalProjectAuthority;

pub const MAX_TERMINAL_TABS: usize = 8;
pub const MAX_TERMINALS_PER_PROJECT: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalCapacityError {
    PerProjectLimit,
    GlobalLimit,
}

impl TerminalCapacityError {
    pub const fn message(self) -> &'static str {
        match self {
            Self::PerProjectLimit => {
                "Maximum 4 terminals per project reached. Kill one to open another."
            }
            Self::GlobalLimit => {
                "Maximum 8 open terminals reached across projects. Kill one or use the other-projects menu."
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
    typed: Option<Vec<u8>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveTabSlot {
    pub tab_id: usize,
    pub project_id: String,
    pub generation: ProjectGeneration,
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
            typed: Some(Vec::new()),
        };
        self.pending_spawns.push(pending.clone());
        self.active_tab_by_project.insert(project_id, tab_id);
        Ok(pending)
    }

    pub(super) fn keep_typed(&mut self, tab_id: usize, bytes: Option<Vec<u8>>) {
        let mut starting = self.pending_spawns.iter_mut();
        if let Some(shell) = starting.find(|it| it.tab_id == tab_id) {
            shell.typed = (shell.typed.take().zip(bytes))
                .map(|(typed, bytes)| [typed, bytes].concat())
                .filter(|typed| typed.len() <= INPUT_BYTES && shell.queued_command.is_none());
        }
    }

    pub(super) fn take_typed(&mut self, tab_id: usize) -> Option<Vec<u8>> {
        let mut starting = self.pending_spawns.iter_mut();
        starting.find(|it| it.tab_id == tab_id)?.typed.take()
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

    /// Returns ordered `(tab_id, is_pending)` entries visible for `project_id` in display order.
    pub fn visible_tab_ids(&self, project_id: &str) -> Vec<(usize, bool)> {
        self.live_tabs
            .iter()
            .filter(|t| t.project_id == project_id)
            .map(|t| (t.tab_id, false))
            .chain(
                self.pending_spawns
                    .iter()
                    .filter(|p| p.project_id == project_id)
                    .map(|p| (p.tab_id, true)),
            )
            .collect()
    }

    /// Reorders live tab `from_tab_id` before/at `to_tab_id` within `project_id` (`T8`).
    pub fn reorder_tab(&mut self, project_id: &str, from_tab_id: usize, to_tab_id: usize) -> bool {
        if from_tab_id == to_tab_id {
            return false;
        }
        let Some(from_idx) = self
            .live_tabs
            .iter()
            .position(|t| t.tab_id == from_tab_id && t.project_id == project_id)
        else {
            return false;
        };
        let Some(to_idx) = self
            .live_tabs
            .iter()
            .position(|t| t.tab_id == to_tab_id && t.project_id == project_id)
        else {
            return false;
        };
        let moved = self.live_tabs.remove(from_idx);
        self.live_tabs.insert(to_idx, moved);
        true
    }

    /// Marks `tab_id` as exited so it can be reaped once in the background.
    pub fn mark_ended(&mut self, tab_id: usize) {
        if let Some(slot) = self.live_tabs.iter_mut().find(|t| t.tab_id == tab_id) {
            slot.ended = true;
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

    /// Reaps only the oldest background-project tab whose child process has already exited (`S-105`).
    /// Exited background tabs are otherwise kept so finished build/test output stays readable until
    /// closed; live background terminals are never auto-killed.
    pub fn reap_oldest_exited_background(&mut self, active_project_id: &str) -> Option<usize> {
        let pos = self
            .live_tabs
            .iter()
            .enumerate()
            .filter(|(_, t)| t.project_id != active_project_id && t.ended)
            .min_by_key(|(_, t)| t.tab_id)
            .map(|(idx, _)| idx)?;
        let evicted = self.live_tabs.remove(pos);
        self.repair_active_tab(&evicted.project_id, evicted.tab_id);
        Some(evicted.tab_id)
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

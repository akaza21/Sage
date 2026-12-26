//! Bounded `HostScoped<String>` (`(HostId, project_id)`) terminal tab and in-flight spawn registry.

use std::collections::HashMap;

use sage_acp_protocol::contract::ProjectGeneration;
use sage_host_protocol::id::{HostId, HostScoped};
use sage_terminal::TerminalScope;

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
    pub host_id: HostId,
    pub project_id: String,
    pub generation: ProjectGeneration,
    pub queued_command: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveTabSlot {
    pub tab_id: usize,
    pub host_id: HostId,
    pub project_id: String,
    pub generation: ProjectGeneration,
    pub ended: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompleteSpawnOutcome {
    Attach {
        tab_id: usize,
        host_id: HostId,
        project_id: String,
        generation: ProjectGeneration,
        queued_command: Option<String>,
    },
    Terminate,
}

/// Pure-Rust `(HostId, project_id)`-scoped terminal tab and in-flight spawn registry.
#[derive(Debug, Default)]
pub struct TerminalTabRegistry {
    live_tabs: Vec<LiveTabSlot>,
    pending_spawns: Vec<PendingSpawn>,
    active_tab_by_scope: HashMap<HostScoped<String>, usize>,
    next_tab_id: usize,
}

impl TerminalTabRegistry {
    pub fn new() -> Self {
        Self {
            live_tabs: Vec::new(),
            pending_spawns: Vec::new(),
            active_tab_by_scope: HashMap::new(),
            next_tab_id: 1,
        }
    }

    pub fn total_count(&self) -> usize {
        self.live_tabs.len() + self.pending_spawns.len()
    }

    pub fn project_count(&self, project_id: &str) -> usize {
        self.project_count_for_host(HostId::Local, project_id)
    }

    pub fn project_count_for_host(&self, host_id: HostId, project_id: &str) -> usize {
        let live = self
            .live_tabs
            .iter()
            .filter(|t| t.host_id == host_id && t.project_id == project_id)
            .count();
        let pending = self
            .pending_spawns
            .iter()
            .filter(|p| p.host_id == host_id && p.project_id == project_id)
            .count();
        live + pending
    }

    pub fn can_spawn_for(&self, project_id: &str) -> Result<(), TerminalCapacityError> {
        self.can_spawn_for_host(HostId::Local, project_id)
    }

    pub fn can_spawn_for_host(
        &self,
        host_id: HostId,
        project_id: &str,
    ) -> Result<(), TerminalCapacityError> {
        if self.total_count() >= MAX_TERMINAL_TABS {
            return Err(TerminalCapacityError::GlobalLimit);
        }
        if self.project_count_for_host(host_id, project_id) >= MAX_TERMINALS_PER_PROJECT {
            return Err(TerminalCapacityError::PerProjectLimit);
        }
        Ok(())
    }

    pub fn begin_spawn(
        &mut self,
        scope: &TerminalScope,
        queued_command: Option<String>,
    ) -> Result<PendingSpawn, TerminalCapacityError> {
        self.begin_spawn_for_host(HostId::Local, scope, queued_command)
    }

    pub fn begin_spawn_for_host(
        &mut self,
        host_id: HostId,
        scope: &TerminalScope,
        queued_command: Option<String>,
    ) -> Result<PendingSpawn, TerminalCapacityError> {
        let project_id = scope.project.as_str().to_owned();
        self.can_spawn_for_host(host_id, &project_id)?;
        let tab_id = self.next_tab_id;
        self.next_tab_id = self.next_tab_id.saturating_add(1);
        let pending = PendingSpawn {
            tab_id,
            host_id,
            project_id: project_id.clone(),
            generation: scope.generation,
            queued_command,
        };
        self.pending_spawns.push(pending.clone());
        self.active_tab_by_scope
            .insert(HostScoped::new(host_id, project_id), tab_id);
        Ok(pending)
    }

    pub fn complete_spawn(
        &mut self,
        tab_id: usize,
        scope: &TerminalScope,
        authority: &TerminalProjectAuthority,
    ) -> CompleteSpawnOutcome {
        self.complete_spawn_for_host(HostId::Local, tab_id, scope, authority)
    }

    pub fn complete_spawn_for_host(
        &mut self,
        host_id: HostId,
        tab_id: usize,
        scope: &TerminalScope,
        authority: &TerminalProjectAuthority,
    ) -> CompleteSpawnOutcome {
        let Some(pos) = self.pending_spawns.iter().position(|p| p.tab_id == tab_id) else {
            return CompleteSpawnOutcome::Terminate;
        };
        let pending = self.pending_spawns.remove(pos);
        if pending.host_id != host_id
            || pending.project_id != scope.project.as_str()
            || pending.generation != scope.generation
            || authority
                .authorize_host(host_id, &scope.project, scope.generation)
                .is_err()
        {
            self.repair_active_tab(pending.host_id, &pending.project_id, tab_id);
            return CompleteSpawnOutcome::Terminate;
        }
        self.live_tabs.push(LiveTabSlot {
            tab_id,
            host_id,
            project_id: pending.project_id.clone(),
            generation: pending.generation,
            ended: false,
        });
        self.active_tab_by_scope
            .entry(HostScoped::new(host_id, pending.project_id.clone()))
            .or_insert(tab_id);
        CompleteSpawnOutcome::Attach {
            tab_id,
            host_id,
            project_id: pending.project_id,
            generation: pending.generation,
            queued_command: pending.queued_command,
        }
    }

    pub fn fail_spawn(&mut self, tab_id: usize) {
        if let Some(pos) = self.pending_spawns.iter().position(|p| p.tab_id == tab_id) {
            let removed = self.pending_spawns.remove(pos);
            self.repair_active_tab(removed.host_id, &removed.project_id, tab_id);
        }
    }

    pub fn close_tab(&mut self, tab_id: usize) -> Option<String> {
        if let Some(pos) = self.live_tabs.iter().position(|t| t.tab_id == tab_id) {
            let slot = self.live_tabs.remove(pos);
            self.repair_active_tab(slot.host_id, &slot.project_id, tab_id);
            return Some(slot.project_id);
        }
        if let Some(pos) = self.pending_spawns.iter().position(|p| p.tab_id == tab_id) {
            let pending = self.pending_spawns.remove(pos);
            self.repair_active_tab(pending.host_id, &pending.project_id, tab_id);
            return Some(pending.project_id);
        }
        None
    }

    pub fn select_tab(&mut self, project_id: &str, tab_id: usize) -> bool {
        self.select_tab_for_host(HostId::Local, project_id, tab_id)
    }

    pub fn select_tab_for_host(
        &mut self,
        host_id: HostId,
        project_id: &str,
        tab_id: usize,
    ) -> bool {
        let belongs =
            self.live_tabs
                .iter()
                .any(|t| t.tab_id == tab_id && t.host_id == host_id && t.project_id == project_id)
                || self.pending_spawns.iter().any(|p| {
                    p.tab_id == tab_id && p.host_id == host_id && p.project_id == project_id
                });
        if belongs {
            self.active_tab_by_scope
                .insert(HostScoped::new(host_id, project_id.to_owned()), tab_id);
        }
        belongs
    }

    pub fn active_tab_id(&self, project_id: &str) -> Option<usize> {
        self.active_tab_id_for_host(HostId::Local, project_id)
    }

    pub fn active_tab_id_for_host(&self, host_id: HostId, project_id: &str) -> Option<usize> {
        let key = HostScoped::new(host_id, project_id.to_owned());
        if let Some(&id) = self.active_tab_by_scope.get(&key) {
            let exists =
                self.live_tabs
                    .iter()
                    .any(|t| t.tab_id == id && t.host_id == host_id && t.project_id == project_id)
                    || self.pending_spawns.iter().any(|p| {
                        p.tab_id == id && p.host_id == host_id && p.project_id == project_id
                    });
            if exists {
                return Some(id);
            }
        }
        self.visible_tab_ids_for_host(host_id, project_id)
            .first()
            .map(|&(id, _)| id)
    }

    pub fn is_pending(&self, tab_id: usize) -> bool {
        self.pending_spawns.iter().any(|p| p.tab_id == tab_id)
    }

    pub fn visible_tab_ids(&self, project_id: &str) -> Vec<(usize, bool)> {
        self.visible_tab_ids_for_host(HostId::Local, project_id)
    }

    pub fn visible_tab_ids_for_host(
        &self,
        host_id: HostId,
        project_id: &str,
    ) -> Vec<(usize, bool)> {
        self.live_tabs
            .iter()
            .filter(|t| t.host_id == host_id && t.project_id == project_id)
            .map(|t| (t.tab_id, false))
            .chain(
                self.pending_spawns
                    .iter()
                    .filter(|p| p.host_id == host_id && p.project_id == project_id)
                    .map(|p| (p.tab_id, true)),
            )
            .collect()
    }

    pub fn reorder_tab(&mut self, project_id: &str, from_tab_id: usize, to_tab_id: usize) -> bool {
        self.reorder_tab_for_host(HostId::Local, project_id, from_tab_id, to_tab_id)
    }

    pub fn reorder_tab_for_host(
        &mut self,
        host_id: HostId,
        project_id: &str,
        from_tab_id: usize,
        to_tab_id: usize,
    ) -> bool {
        if from_tab_id == to_tab_id {
            return false;
        }
        let Some(from_idx) = self.live_tabs.iter().position(|t| {
            t.tab_id == from_tab_id && t.host_id == host_id && t.project_id == project_id
        }) else {
            return false;
        };
        let Some(to_idx) = self.live_tabs.iter().position(|t| {
            t.tab_id == to_tab_id && t.host_id == host_id && t.project_id == project_id
        }) else {
            return false;
        };
        let moved = self.live_tabs.remove(from_idx);
        self.live_tabs.insert(to_idx, moved);
        true
    }

    pub fn mark_ended(&mut self, tab_id: usize) {
        if let Some(slot) = self.live_tabs.iter_mut().find(|t| t.tab_id == tab_id) {
            slot.ended = true;
        }
    }

    pub fn other_project_tabs(&self, active_project_id: &str) -> Vec<(usize, String, bool, bool)> {
        self.other_project_tabs_for_host(HostId::Local, active_project_id)
    }

    pub fn other_project_tabs_for_host(
        &self,
        host_id: HostId,
        active_project_id: &str,
    ) -> Vec<(usize, String, bool, bool)> {
        let mut items: Vec<(usize, String, bool, bool)> = self
            .live_tabs
            .iter()
            .filter(|t| t.host_id != host_id || t.project_id != active_project_id)
            .map(|t| (t.tab_id, t.project_id.clone(), false, t.ended))
            .chain(
                self.pending_spawns
                    .iter()
                    .filter(|p| p.host_id != host_id || p.project_id != active_project_id)
                    .map(|p| (p.tab_id, p.project_id.clone(), true, false)),
            )
            .collect();
        items.sort_by_key(|(id, _, _, _)| *id);
        items
    }

    pub fn reap_oldest_exited_background(&mut self, active_project_id: &str) -> Option<usize> {
        self.reap_oldest_exited_background_for_host(HostId::Local, active_project_id)
    }

    pub fn reap_oldest_exited_background_for_host(
        &mut self,
        host_id: HostId,
        active_project_id: &str,
    ) -> Option<usize> {
        let pos = self
            .live_tabs
            .iter()
            .enumerate()
            .filter(|(_, t)| (t.host_id != host_id || t.project_id != active_project_id) && t.ended)
            .min_by_key(|(_, t)| t.tab_id)
            .map(|(idx, _)| idx)?;
        let evicted = self.live_tabs.remove(pos);
        self.repair_active_tab(evicted.host_id, &evicted.project_id, evicted.tab_id);
        Some(evicted.tab_id)
    }

    pub fn reap_project(&mut self, project_id: &str) -> Vec<usize> {
        self.reap_project_for_host(HostId::Local, project_id)
    }

    pub fn reap_project_for_host(&mut self, host_id: HostId, project_id: &str) -> Vec<usize> {
        let mut removed_live = Vec::new();
        self.live_tabs.retain(|t| {
            if t.host_id == host_id && t.project_id == project_id {
                removed_live.push(t.tab_id);
                false
            } else {
                true
            }
        });
        self.pending_spawns
            .retain(|p| !(p.host_id == host_id && p.project_id == project_id));
        self.active_tab_by_scope
            .remove(&HostScoped::new(host_id, project_id.to_owned()));
        removed_live
    }

    fn repair_active_tab(&mut self, host_id: HostId, project_id: &str, closed_tab_id: usize) {
        let key = HostScoped::new(host_id, project_id.to_owned());
        if self.active_tab_by_scope.get(&key) != Some(&closed_tab_id) {
            return;
        }
        let visible = self.visible_tab_ids_for_host(host_id, project_id);
        let next = visible
            .iter()
            .map(|&(id, _)| id)
            .rev()
            .find(|&id| id < closed_tab_id)
            .or_else(|| visible.first().map(|&(id, _)| id));
        match next {
            Some(id) => {
                self.active_tab_by_scope.insert(key, id);
            }
            None => {
                self.active_tab_by_scope.remove(&key);
            }
        }
    }
}

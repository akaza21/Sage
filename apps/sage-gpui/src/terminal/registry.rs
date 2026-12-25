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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabPhase {
    Starting,
    Running,
    Ended,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalSlot {
    pub tab_id: usize,
    pub project_id: String,
    pub generation: ProjectGeneration,
    pub phase: TabPhase,
    pub queued_command: Option<String>,
    pub(super) typed: Option<Vec<u8>>,
}

#[derive(Debug, Default)]
pub struct TerminalTabRegistry {
    started_then_starting: Vec<TerminalSlot>,
    active_tab_by_project: HashMap<String, usize>,
    last_tab_id: usize,
}

impl TerminalTabRegistry {
    pub fn total_count(&self) -> usize {
        self.started_then_starting.len()
    }

    pub fn tabs_of(&self, project_id: &str) -> impl DoubleEndedIterator<Item = &TerminalSlot> {
        let slots = self.started_then_starting.iter();
        slots.filter(move |slot| slot.project_id == project_id)
    }

    pub fn project_count(&self, project_id: &str) -> usize {
        self.tabs_of(project_id).count()
    }

    pub fn can_spawn_for(&self, project_id: &str) -> Result<(), TerminalCapacityError> {
        if self.project_count(project_id) >= MAX_TERMINALS_PER_PROJECT {
            return Err(TerminalCapacityError::PerProjectLimit);
        }
        if self.total_count() >= MAX_TERMINAL_TABS {
            return Err(TerminalCapacityError::GlobalLimit);
        }
        Ok(())
    }

    pub fn begin_spawn(
        &mut self,
        scope: &TerminalScope,
        queued_command: Option<String>,
    ) -> Result<usize, TerminalCapacityError> {
        let project_id = scope.project.as_str().to_owned();
        self.can_spawn_for(&project_id)?;
        self.last_tab_id += 1;
        let tab_id = self.last_tab_id;
        self.active_tab_by_project
            .insert(project_id.clone(), tab_id);
        self.started_then_starting.push(TerminalSlot {
            tab_id,
            project_id,
            generation: scope.generation,
            phase: TabPhase::Starting,
            queued_command,
            typed: Some(Vec::new()),
        });
        Ok(tab_id)
    }

    pub fn complete_spawn(
        &mut self,
        tab_id: usize,
        scope: &TerminalScope,
        authority: &TerminalProjectAuthority,
    ) -> Option<TerminalSlot> {
        let mut slot = self.take(|slot| slot.tab_id == tab_id && slot.is_starting())?;
        let is_current = slot.project_id == scope.project.as_str()
            && slot.generation == scope.generation
            && authority
                .authorize(&scope.project, scope.generation)
                .is_ok();
        if !is_current {
            self.repair_active_tab(&slot);
            return None;
        }
        slot.phase = TabPhase::Running;
        let slots = &mut self.started_then_starting;
        let after_started = slots.partition_point(|slot| !slot.is_starting());
        let running = TerminalSlot {
            queued_command: None,
            typed: None,
            ..slot.clone()
        };
        slots.insert(after_started, running);
        Some(slot)
    }

    pub(super) fn keep_typed(&mut self, tab_id: usize, bytes: Option<Vec<u8>>) {
        let mut slots = self.started_then_starting.iter_mut();
        if let Some(slot) = slots.find(|slot| slot.tab_id == tab_id && slot.is_starting()) {
            let typed = slot.typed.take().zip(bytes);
            slot.typed = typed
                .map(|(typed, bytes)| [typed, bytes].concat())
                .filter(|typed| typed.len() <= INPUT_BYTES && slot.queued_command.is_none());
        }
    }

    pub fn close_tab(&mut self, tab_id: usize) -> Option<String> {
        let slot = self.take(|slot| slot.tab_id == tab_id)?;
        self.repair_active_tab(&slot);
        Some(slot.project_id)
    }

    pub fn select_tab(&mut self, project_id: &str, tab_id: usize) -> bool {
        let belongs = self.has_tab(project_id, tab_id);
        if belongs {
            self.active_tab_by_project
                .insert(project_id.to_owned(), tab_id);
        }
        belongs
    }

    pub fn active_tab_id(&self, project_id: &str) -> Option<usize> {
        let chosen = self.active_tab_by_project.get(project_id).copied();
        chosen
            .filter(|tab_id| self.has_tab(project_id, *tab_id))
            .or_else(|| self.tabs_of(project_id).next().map(|slot| slot.tab_id))
    }

    pub fn is_starting(&self, tab_id: usize) -> bool {
        let mut slots = self.started_then_starting.iter();
        slots.any(|slot| slot.tab_id == tab_id && slot.is_starting())
    }

    pub fn reorder_tab(&mut self, project_id: &str, from_tab_id: usize, to_tab_id: usize) -> bool {
        let place = |tab_id| {
            self.started_then_starting.iter().position(|slot| {
                slot.tab_id == tab_id && slot.project_id == project_id && !slot.is_starting()
            })
        };
        let (Some(from), Some(to)) = (place(from_tab_id), place(to_tab_id)) else {
            return false;
        };
        let moved = self.started_then_starting.remove(from);
        self.started_then_starting.insert(to, moved);
        from != to
    }

    pub fn mark_ended(&mut self, tab_id: usize) {
        let mut slots = self.started_then_starting.iter_mut();
        if let Some(slot) = slots.find(|slot| slot.tab_id == tab_id) {
            slot.phase = TabPhase::Ended;
        }
    }

    pub fn tabs_outside(&self, project_id: &str) -> Vec<&TerminalSlot> {
        let slots = self.started_then_starting.iter();
        let mut others: Vec<_> = slots.filter(|slot| slot.project_id != project_id).collect();
        others.sort_by_key(|slot| slot.tab_id);
        others
    }

    pub fn reap_oldest_exited_background(&mut self, active_project_id: &str) -> Option<usize> {
        let others = self.tabs_outside(active_project_id);
        let oldest = others.iter().find(|slot| slot.phase == TabPhase::Ended)?;
        let tab_id = oldest.tab_id;
        self.close_tab(tab_id).map(|_| tab_id)
    }

    pub fn reap_project(&mut self, project_id: &str) -> Vec<usize> {
        let ended = self.tabs_of(project_id).map(|slot| slot.tab_id).collect();
        self.started_then_starting
            .retain(|slot| slot.project_id != project_id);
        self.active_tab_by_project.remove(project_id);
        ended
    }

    fn has_tab(&self, project_id: &str, tab_id: usize) -> bool {
        self.tabs_of(project_id).any(|slot| slot.tab_id == tab_id)
    }

    fn take(&mut self, wanted: impl Fn(&TerminalSlot) -> bool) -> Option<TerminalSlot> {
        let at = self.started_then_starting.iter().position(wanted)?;
        Some(self.started_then_starting.remove(at))
    }

    fn repair_active_tab(&mut self, closed: &TerminalSlot) {
        let project_id = &closed.project_id;
        if self.active_tab_by_project.get(project_id) != Some(&closed.tab_id) {
            return;
        }
        let left: Vec<_> = self.tabs_of(project_id).map(|slot| slot.tab_id).collect();
        let before = left.iter().rev().find(|tab_id| **tab_id < closed.tab_id);
        let next = before.or(left.first()).copied();
        match next {
            Some(tab_id) => self
                .active_tab_by_project
                .insert(project_id.clone(), tab_id),
            None => self.active_tab_by_project.remove(project_id),
        };
    }
}

impl TerminalSlot {
    pub fn is_starting(&self) -> bool {
        self.phase == TabPhase::Starting
    }
}

//! Safe retirement of untouched auto-started Editor terminal shells when Editor or dock hides (`#1438`).
//!
//! Never terminates a terminal that has received user input, a queued command, or belongs to Agent mode.

use super::TerminalDock;
use super::session::TerminalTab;

impl TerminalDock {
    pub(super) fn note_editor_spawn(&mut self, tab_id: usize) {
        let (registry, sessions) = (&self.registry, &self.sessions);
        self.sleepable_tabs
            .retain(|id| registry.is_starting(*id) || sessions.contains_key(id));
        self.sleepable_tabs.insert(tab_id);
    }

    pub(super) fn input_tab_mut(&mut self) -> Option<&mut TerminalTab> {
        let tab_id = self.active_tab_id()?;
        self.sleepable_tabs.remove(&tab_id);
        self.sessions.get_mut(&tab_id)
    }

    pub(super) fn mark_tab_used(&mut self, tab_id: usize) {
        self.sleepable_tabs.remove(&tab_id);
    }

    pub(super) fn leave_editor_mode(&mut self, dock_visible: bool) {
        let idle = std::mem::take(&mut self.sleepable_tabs);
        for tab_id in idle.into_iter().filter(|_| !dock_visible) {
            self.retire_sleepable_tab(tab_id);
        }
    }

    fn retire_sleepable_tab(&mut self, tab_id: usize) {
        let Some(scoped) = self.registry.close_tab_scoped(tab_id) else {
            return;
        };
        self.sessions.remove(&tab_id);
        if self
            .registry
            .project_count_for_host(scoped.host_id, &scoped.value)
            == 0
        {
            self.auto_started_projects.remove(&scoped);
        }
        self.status = None;
    }
}

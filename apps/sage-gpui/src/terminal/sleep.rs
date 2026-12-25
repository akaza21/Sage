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
        let tab = self.sessions.get_mut(&tab_id)?;
        tab.cleared_rows = 0;
        Some(tab)
    }

    pub(super) fn leave_editor_mode(&mut self, dock_visible: bool) {
        let idle = std::mem::take(&mut self.sleepable_tabs);
        for tab_id in idle.into_iter().filter(|_| !dock_visible) {
            let Some(project_id) = self.registry.close_tab(tab_id) else {
                continue;
            };
            self.sessions.remove(&tab_id);
            if self.registry.project_count(&project_id) == 0 {
                self.auto_started_projects.remove(&project_id);
            }
            self.status = None;
        }
    }
}

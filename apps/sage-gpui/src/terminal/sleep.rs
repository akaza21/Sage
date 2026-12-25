//! Editor bottom-dock sleep (`AGENTS.md`: heavy inactive views must unmount or sleep). Leaving
//! Editor mode with the dock hidden retires every shell the Editor dock spawned that nobody typed
//! into (PTY process, reader task, `Term` grid); returning to Editor auto-starts a fresh one.
//! Typed-into, queued-command, and Agent-spawned shells keep running.

use super::TerminalDock;
use super::session::TerminalTab;

impl TerminalDock {
    /// Records an idle tab the Editor dock just reserved, pruning ids of closed tabs.
    pub(super) fn note_editor_spawn(&mut self, tab_id: usize) {
        let (registry, sessions) = (&self.registry, &self.sessions);
        self.sleepable_tabs
            .retain(|id| registry.is_pending(*id) || sessions.contains_key(id));
        self.sleepable_tabs.insert(tab_id);
    }

    /// The active tab as a target for user input: once written to, a tab never sleeps.
    pub(super) fn input_tab_mut(&mut self) -> Option<&mut TerminalTab> {
        let id = self.registry.active_tab_id(&self.active_project_key())?;
        self.sleepable_tabs.remove(&id);
        let tab = self.sessions.get_mut(&id)?;
        tab.cleared_rows = 0;
        Some(tab)
    }

    /// Editor -> Agent: Agent mode showing the dock adopts its tabs; otherwise idle ones retire.
    pub(super) fn leave_editor_mode(&mut self, dock_visible: bool) {
        for tab_id in std::mem::take(&mut self.sleepable_tabs) {
            let Some(project_id) = (!dock_visible)
                .then(|| self.registry.close_tab(tab_id))
                .flatten()
            else {
                continue;
            };
            if let Some(tab) = self.sessions.remove(&tab_id) {
                tab.pty.close();
            }
            if self.registry.project_count(&project_id) == 0 {
                self.auto_started_projects.remove(&project_id);
            }
            self.status = None;
        }
    }
}

//! Editor bottom-dock sleep (`AGENTS.md`: heavy inactive views must unmount or sleep). Leaving
//! Editor mode with the dock hidden retires every shell the Editor dock spawned that nobody typed
//! into (PTY process, reader task, `Term` grid); returning to Editor auto-starts a fresh one.
//! Typed-into, queued-command, and Agent-spawned shells keep running.

use sage_host_protocol::id::HostScoped;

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
        let id = self
            .registry
            .active_tab_id_for_host(self.active_host_id(), &self.active_project_key())?;
        self.sleepable_tabs.remove(&id);
        self.sessions.get_mut(&id)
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
            let removed_host = self.sessions.remove(&tab_id).map(|tab| {
                let host_id = tab.host_id;
                tab.pty.close();
                host_id
            });
            if let Some(host_id) = removed_host {
                if self.registry.project_count_for_host(host_id, &project_id) == 0 {
                    self.auto_started_projects
                        .remove(&HostScoped::new(host_id, project_id));
                }
            } else {
                self.auto_started_projects.retain(|k| {
                    k.value != project_id
                        || self.registry.project_count_for_host(k.host_id, &k.value) > 0
                });
            }
            self.status = None;
        }
    }
}

use gpui::Context;

use crate::state::{EditorTabKind, WorkbenchState};

const MAX_CLOSED_TABS: usize = 10;

impl WorkbenchState {
    pub(crate) fn has_closed_tab(&self) -> bool {
        self.last_closed_tab().is_some()
    }

    fn last_closed_tab(&self) -> Option<usize> {
        let open = self.active_project.as_ref()?;
        let mut closed = self.editor_folders.closed.iter();
        closed.rposition(|tab| {
            let place = tab.kind.project_resource();
            place.is_some_and(|(project_id, _)| project_id == open.id)
        })
    }

    pub(crate) fn reopen_closed_tab(&mut self, cx: &mut Context<Self>) {
        let Some(index) = self.last_closed_tab() else {
            return;
        };
        let tab = self.editor_folders.closed.remove(index);
        let id = tab.id.clone();
        if !self.editor_tabs.iter().any(|open| open.id == id) {
            if !self.ensure_editor_tab_slot() {
                return cx.notify();
            }
            self.editor_tabs.push(tab);
        }
        self.ask_editor_focus();
        self.activate_resource_tab(id, cx);
    }

    pub(super) fn remember_closed_tab(&mut self, tab_id: &str) {
        let tab = self.editor_tabs.iter().find(|tab| tab.id == tab_id);
        let Some(mut tab) = tab.cloned() else {
            return;
        };
        match &mut tab.kind {
            EditorTabKind::File { dirty, .. } => *dirty = false,
            EditorTabKind::Diff { .. } => {}
            EditorTabKind::Settings | EditorTabKind::Review { .. } => return,
        }
        let closed = &mut self.editor_folders.closed;
        closed.retain(|other| other.id != tab_id);
        if closed.len() == MAX_CLOSED_TABS {
            closed.remove(0);
        }
        closed.push(tab);
    }
}

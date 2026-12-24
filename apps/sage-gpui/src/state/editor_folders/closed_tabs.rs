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
        let mut tab = self.editor_folders.closed[index].clone();
        let id = tab.id.clone();
        if !self.editor_tabs.iter().any(|open| open.id == id) {
            if !self.ensure_editor_tab_slot() {
                return cx.notify();
            }
            if let EditorTabKind::File {
                project_id,
                resource,
                dirty,
            } = &mut tab.kind
            {
                *dirty = self.has_dirty_editor_tab(project_id, resource);
            }
            self.editor_tabs.push(tab);
        }
        self.editor_folders.closed.retain(|closed| closed.id != id);
        self.ask_editor_focus();
        self.activate_resource_tab(id, cx);
    }

    pub(crate) fn remember_closed_tab(&mut self, tab_id: &str) {
        let tab = self.every_editor_tab().find(|tab| tab.id == tab_id);
        let Some(tab) = tab.cloned() else {
            return;
        };
        if !matches!(
            tab.kind,
            EditorTabKind::File { .. } | EditorTabKind::Diff { .. }
        ) || tab.kind.is_untitled()
        {
            return;
        }
        let closed = &mut self.editor_folders.closed;
        closed.retain(|other| other.id != tab_id);
        if closed.len() == MAX_CLOSED_TABS {
            closed.remove(0);
        }
        closed.push(tab);
    }
}

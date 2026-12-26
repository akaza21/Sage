use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::resource::ResourceRef;

use super::{EditorFolders, EditorSideAt};
use crate::state::{EditorTab, WorkbenchState};

const MAX_PROJECTS: usize = 64;

impl EditorFolders {
    pub(super) fn cap_parked(&mut self) {
        while self.parked.len() > MAX_PROJECTS {
            let clean_pos = self
                .parked
                .iter()
                .position(|(id, tabs)| {
                    !tabs.tabs().any(EditorTab::is_unsaved)
                        && id.as_deref().is_none_or(|pid| !self.changed.contains(pid))
                })
                .or_else(|| {
                    self.parked
                        .iter()
                        .position(|(_, tabs)| !tabs.tabs().any(EditorTab::is_unsaved))
                })
                .unwrap_or(0);
            self.parked.remove(clean_pos);
        }
    }
}

impl WorkbenchState {
    pub fn parked_folder_count(&self) -> usize {
        self.editor_folders.parked.len()
    }

    pub(crate) fn is_diff_tab_visible(
        &self,
        at: EditorSideAt,
        tab_id: &str,
        project_id: &str,
        resource: &ResourceRef,
    ) -> bool {
        if self.window_mode != WorkbenchWindowMode::Editor
            || self
                .active_project
                .as_ref()
                .is_none_or(|p| p.id != project_id)
            || !self.is_editor_tab_drawn(at, tab_id)
        {
            return false;
        }
        let tabs = if at == self.active_editor_side() {
            &self.editor_tabs
        } else if let Some(other) = &self.editor_folders.other_side {
            &other.tabs
        } else {
            return false;
        };
        tabs.iter()
            .any(|t| t.id == tab_id && t.kind.project_resource() == Some((project_id, resource)))
    }

    pub(crate) fn visible_active_side_tabs(&self) -> [Option<(EditorSideAt, String)>; 2] {
        let at = self.active_editor_side();
        let primary = self.active_editor_tab_id.clone().map(|id| (at, id));
        let secondary = self
            .editor_folders
            .other_side
            .as_ref()
            .and_then(|side| side.active_tab_id.clone())
            .map(|id| (at.other(), id));
        [primary, secondary]
    }

    pub(crate) fn is_editor_tab_unsaved(&self, at: EditorSideAt, tab_id: &str) -> bool {
        self.every_editor_tab_by_side()
            .any(|(side, tab)| side == at && tab.id == tab_id && tab.is_unsaved())
    }
}

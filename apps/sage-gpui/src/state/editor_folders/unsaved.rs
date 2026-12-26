use std::collections::HashSet;

use gpui::Context;
use sage_core::error::AppResult;
use sage_domain::resource::ResourceRef;

use crate::state::{EditorTab, WorkbenchState};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UnsavedFiles {
    pub count: usize,
    pub folders: Vec<String>,
}

impl UnsavedFiles {
    pub fn text(&self, short: bool) -> Option<String> {
        match (self.count, self.folders.as_slice()) {
            (0, _) => None,
            (count, _) if short => Some(format!("{count} unsaved")),
            (count, [folder]) => Some(format!("{count} unsaved in {folder}")),
            (count, folders) => Some(format!("{count} unsaved in {} folders", folders.len())),
        }
    }
}

impl WorkbenchState {
    pub fn has_dirty_editor_tab(&self, project_id: &str, resource: &ResourceRef) -> bool {
        self.every_editor_tab().any(|tab| {
            tab.is_unsaved() && tab.kind.project_resource() == Some((project_id, resource))
        })
    }

    pub(crate) fn unsaved_file_in_root(
        &self,
        project_id: &str,
        root_id: &str,
    ) -> Option<ResourceRef> {
        self.every_editor_tab()
            .filter(|tab| tab.is_unsaved() && !tab.kind.is_untitled())
            .filter_map(|tab| tab.kind.project_resource())
            .find(|(id, resource)| *id == project_id && resource.root_id == root_id)
            .map(|(_, resource)| resource.clone())
    }

    pub(crate) fn note_untitled_kept(&mut self, tab_id: &str, is_kept: bool) {
        if is_kept {
            self.editor_folders.lost_at_quit.remove(tab_id);
        } else {
            self.editor_folders.lost_at_quit.insert(tab_id.to_owned());
        }
    }

    fn outlasts_quit(&self, tab: &EditorTab) -> bool {
        let lost = self.editor_folders.lost_at_quit.contains(&tab.id)
            || self
                .hosts
                .workspaces
                .iter()
                .any(|(_, ws)| ws.editor_folders.lost_at_quit.contains(&tab.id));
        tab.kind.is_untitled() && !lost
    }

    pub fn unsaved_files(&self) -> UnsavedFiles {
        let tabs = self.every_editor_tab();
        self.summarize_unsaved(tabs.filter(|tab| !self.outlasts_quit(tab)))
    }

    pub(crate) fn unsaved_file_in(&self, project_id: &str) -> AppResult<Option<ResourceRef>> {
        let in_a_tab = self
            .every_editor_tab()
            .filter(|tab| tab.is_unsaved())
            .filter_map(|tab| tab.kind.project_resource())
            .find(|(id, _)| *id == project_id)
            .map(|(_, resource)| resource.clone());
        if in_a_tab.is_some() {
            return Ok(in_a_tab);
        }
        let mut stored = self
            .runtime
            .unsaved_editor_files(self.active_host_id(), project_id)?;
        Ok(stored.pop())
    }

    pub(crate) fn quit_without_saving(&self) {
        let files: Vec<_> = self
            .every_editor_tab()
            .filter(|tab| tab.is_unsaved() && !tab.kind.is_untitled())
            .filter_map(|tab| tab.kind.project_resource())
            .map(|(id, resource)| (id.to_owned(), resource.clone()))
            .collect();
        self.runtime.quit_without_saving(&files);
    }

    pub fn unsaved_files_in_other_folders(&self) -> UnsavedFiles {
        let parked = self.editor_folders.parked.iter();
        self.summarize_unsaved(parked.flat_map(|(_, tabs)| tabs.tabs()))
    }

    fn summarize_unsaved<'a>(&self, tabs: impl Iterator<Item = &'a EditorTab>) -> UnsavedFiles {
        let mut seen = HashSet::new();
        let mut project_ids: Vec<&str> = Vec::new();
        for tab in tabs.filter(|tab| tab.is_unsaved()) {
            if let Some((project_id, _)) = tab.kind.project_resource()
                && seen.insert(tab.id.as_str())
                && !project_ids.contains(&project_id)
            {
                project_ids.push(project_id);
            }
        }
        UnsavedFiles {
            count: seen.len(),
            folders: project_ids
                .into_iter()
                .map(|id| {
                    self.projects
                        .iter()
                        .chain(
                            self.hosts
                                .workspaces
                                .iter()
                                .flat_map(|(_, ws)| ws.projects.iter()),
                        )
                        .find(|p| p.id == id)
                        .map_or_else(|| "a chat without a folder".to_owned(), |p| p.name.clone())
                })
                .collect(),
        }
    }

    pub fn show_unsaved_file_in_other_folder(&mut self, cx: &mut Context<Self>) {
        let target = self
            .editor_folders
            .parked
            .iter()
            .filter(|(_, tabs)| tabs.tabs().any(EditorTab::is_unsaved))
            .find_map(|(id, tabs)| {
                let side = &tabs.active_side;
                let mut unsaved = side.tabs.iter().filter(|tab| tab.is_unsaved());
                let tab = unsaved
                    .clone()
                    .find(|tab| Some(&tab.id) == side.active_tab_id.as_ref())
                    .or_else(|| unsaved.next());
                Some((id.clone()?, tab.map(|tab| tab.id.clone())))
            });
        let Some((project_id, tab_id)) = target else {
            return;
        };
        self.ensure_nav_history_seeded();
        if !self.ensure_project_active(&project_id, cx) {
            return;
        }
        if let Some(tab_id) = tab_id {
            self.select_editor_tab(tab_id, cx);
        }
        self.record_current_nav_entry();
        cx.notify();
    }
}

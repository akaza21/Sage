use std::collections::HashSet;

use gpui::{AppContext as _, Context};
use sage_core::error::AppError;
use sage_domain::resource::ResourceRef;
use sage_workbench_store::{EditorPlace, SavedEditorTab, SavedEditorTabs};

use crate::state::{EditorTab, EditorTabKind, WorkbenchState};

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
        let is_in_reach = tab.kind.project_resource().is_none_or(|(project_id, _)| {
            let host_id = self.runtime.host_for_project(project_id);
            self.is_host_connected(&host_id)
        });
        tab.kind.is_untitled() && !lost && is_in_reach
    }

    pub fn unsaved_files(&self) -> UnsavedFiles {
        let tabs = self.every_editor_tab();
        self.summarize_unsaved(tabs.filter(|tab| !self.outlasts_quit(tab)))
    }

    pub(crate) fn unsaved_file_in_a_tab(&self, project_id: &str) -> Option<ResourceRef> {
        self.every_editor_tab()
            .filter(|tab| tab.is_unsaved())
            .filter_map(|tab| tab.kind.project_resource())
            .find(|(id, _)| *id == project_id)
            .map(|(_, resource)| resource.clone())
    }

    pub(in crate::state) fn load_unsaved_remote_files(&mut self, cx: &mut Context<Self>) {
        let host_id = self.active_host_id();
        let folders = &mut self.editor_folders;
        if host_id.is_local() || std::mem::replace(&mut folders.asked_for_unsaved, true) {
            return;
        }
        let projects: Vec<String> = self.projects.iter().map(|p| p.id.clone()).collect();
        let rt = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let read = cx.background_spawn(async move {
                let files = rt.unsaved_editor_files(host_id, projects)?;
                let files = files.into_iter().filter(|(_, files)| !files.is_empty());
                let with_tabs = files.map(|(id, files)| {
                    let saved = rt.settings().editor_open_tabs(&id).ok().flatten();
                    (id, saved.unwrap_or_default(), files)
                });
                Ok::<_, AppError>(with_tabs.collect::<Vec<_>>())
            });
            let read = read.await;
            let _ = this.update(cx, |state, cx| {
                if state.active_host_id() != host_id {
                    let left = state.hosts.workspaces.entry_mut(host_id);
                    left.editor_folders.asked_for_unsaved = false;
                    return;
                }
                match read {
                    Ok(kept) => {
                        for (project_id, saved, files) in kept {
                            state.mark_unsaved(&project_id, saved, files);
                        }
                        state.editor_folders.cap_parked();
                        cx.notify();
                    }
                    Err(error) => {
                        state.editor_folders.asked_for_unsaved = false;
                        tracing::warn!(%error, "unsaved text on another computer was not listed");
                    }
                }
            });
        })
        .detach();
    }

    fn mark_unsaved(&mut self, project_id: &str, saved: SavedEditorTabs, files: Vec<ResourceRef>) {
        if self.needs_unsaved_park(project_id) {
            let sides = std::iter::once(&saved.active_side).chain(&saved.other_side);
            let opened = sides.flat_map(|side| &side.tabs).map(|tab| match tab {
                SavedEditorTab::File { resource, .. } | SavedEditorTab::Diff { resource, .. } => {
                    resource
                }
            });
            let root_ids = opened.chain(&files);
            let root_ids = root_ids.map(|file| file.root_id.clone()).collect();
            let tabs = self.build_folder_tabs(project_id, saved, files, &root_ids);
            let parked = &mut self.editor_folders.parked;
            parked.insert(0, (Some(project_id.to_owned()), tabs));
            return;
        }
        for file in files {
            let kept = self.restored_file(project_id, file, EditorPlace::default(), true);
            let mut is_open = false;
            for tab in self.every_editor_tab_mut().filter(|tab| tab.id == kept.id) {
                is_open = true;
                if let EditorTabKind::File { dirty, .. } = &mut tab.kind {
                    *dirty = true;
                }
            }
            if is_open {
                continue;
            }
            if self.editor_folders.shown.as_deref() == Some(project_id) {
                self.editor_tabs.push(kept);
                continue;
            }
            let mut parked = self.editor_folders.parked.iter_mut();
            if let Some((_, tabs)) = parked.find(|(id, _)| id.as_deref() == Some(project_id)) {
                tabs.active_side.tabs.push(kept);
            }
        }
    }

    pub(crate) fn quit_without_saving(&mut self) {
        let files: Vec<_> = self
            .every_editor_tab()
            .filter(|tab| tab.is_unsaved() && !tab.kind.is_untitled())
            .filter_map(|tab| tab.kind.project_resource())
            .map(|(id, resource)| (id.to_owned(), resource.clone()))
            .collect();
        for done in self.runtime.quit_without_saving(files) {
            self.wait_before_quit(done, None);
        }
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
                let is_shown = |tab: &&EditorTab| {
                    let mut sides = tabs.sides();
                    sides.any(|side| side.active_tab_id.as_ref() == Some(&tab.id))
                };
                let unsaved = || tabs.tabs().filter(|tab| tab.is_unsaved());
                let tab = unsaved().find(is_shown).or_else(|| unsaved().next());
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
            self.use_side_of_tab(&tab_id);
            self.select_editor_tab(tab_id, cx);
        }
        self.record_current_nav_entry();
        cx.notify();
    }

    pub(in crate::state) fn park_folders_with_unsaved_text(&mut self) {
        if self.active_host_id().is_remote() {
            return;
        }
        let Ok(ids) = self
            .runtime
            .settings()
            .projects_with_unsaved_editor_buffers(self.runtime.database())
        else {
            return;
        };
        for id in ids {
            if self.needs_unsaved_park(&id) {
                let tabs = self.take_folder_tabs(Some(&id));
                self.editor_folders.parked.insert(0, (Some(id), tabs));
            }
        }
        self.editor_folders.cap_parked();
    }

    fn needs_unsaved_park(&self, id: &str) -> bool {
        let folders = &self.editor_folders;
        let known = folders.shown.as_deref() == Some(id)
            || folders.parked.iter().any(|(p, _)| p.as_deref() == Some(id));
        !known && self.projects.iter().any(|p| p.id == id)
    }

    pub(in crate::state) fn park_folders_with_unsaved_text_async(
        &mut self,
        cx: &mut Context<Self>,
    ) {
        if self.active_host_id().is_remote() {
            return;
        }
        self.editor_folders.park_unsaved_gen = self.editor_folders.park_unsaved_gen.wrapping_add(1);
        let generation = self.editor_folders.park_unsaved_gen;
        let candidates: Vec<String> = self
            .projects
            .iter()
            .map(|p| &p.id)
            .filter(|id| self.needs_unsaved_park(id))
            .cloned()
            .collect();
        if candidates.is_empty() {
            return;
        }
        let rt = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let entries = cx
                .background_executor()
                .spawn(async move { rt.load_unsaved_park_folders(&candidates) })
                .await;
            if entries.is_empty() {
                return;
            }
            let _ = this.update(cx, |state, cx| {
                if state.editor_folders.park_unsaved_gen != generation {
                    return;
                }
                let mut added = false;
                for (id, saved, unsaved, root_ids) in entries {
                    if state.needs_unsaved_park(&id) {
                        let tabs = state.build_folder_tabs(&id, saved, unsaved, &root_ids);
                        state.editor_folders.parked.insert(0, (Some(id), tabs));
                        added = true;
                    }
                }
                if added {
                    state.editor_folders.cap_parked();
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

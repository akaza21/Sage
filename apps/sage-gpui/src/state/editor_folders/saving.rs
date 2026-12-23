use std::time::Duration;

use gpui::Context;
use sage_git::diff::GitDiffScope;
use sage_workbench_store::{SavedEditorSide, SavedEditorTab, SavedEditorTabs};

use super::EditorSide;
use crate::runtime::BackendRuntime;
use crate::state::{EditorTab, EditorTabKind, WorkbenchState};

const SAVE_DELAY: Duration = Duration::from_millis(500);

impl WorkbenchState {
    pub(in crate::state) fn save_editor_tabs_soon(&mut self, cx: &mut Context<Self>) {
        let shown = self.editor_folders.shown.clone();
        self.editor_folders.changed.extend(shown);
        self.start_editor_tabs_save(cx);
    }

    pub(super) fn start_editor_tabs_save(&mut self, cx: &mut Context<Self>) {
        if self.editor_folders.save_task.is_some() {
            return;
        }
        self.editor_folders.save_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_DELAY).await;
            let Ok((runtime, folders)) = this.update(cx, |state, _| {
                (state.runtime.clone(), state.take_changed_editor_folders())
            }) else {
                return;
            };
            cx.background_executor()
                .spawn(async move { write_editor_folders(&runtime, folders) })
                .await;
            let _ = this.update(cx, |state, cx| {
                state.editor_folders.save_task = None;
                if !state.editor_folders.changed.is_empty() {
                    state.start_editor_tabs_save(cx);
                }
            });
        }));
    }

    pub fn flush_editor_tabs(&mut self) {
        let folders = self.take_changed_editor_folders();
        write_editor_folders(&self.runtime, folders);
    }

    fn take_changed_editor_folders(&mut self) -> Vec<(String, SavedEditorTabs)> {
        std::mem::take(&mut self.editor_folders.changed)
            .into_iter()
            .filter(|id| self.projects.iter().any(|project| project.id == *id))
            .filter_map(|id| self.saved_folder_tabs(&id).map(|tabs| (id, tabs)))
            .collect()
    }

    fn saved_folder_tabs(&self, project_id: &str) -> Option<SavedEditorTabs> {
        let folders = &self.editor_folders;
        let side = |side: &EditorSide| saved_side(&side.tabs, side.active_tab_id.as_deref());
        if folders.shown.as_deref() == Some(project_id) {
            return Some(SavedEditorTabs {
                active_side: saved_side(&self.editor_tabs, self.active_editor_tab_id.as_deref()),
                other_side: folders.other_side.as_ref().map(side),
                right_is_active: folders.right_is_active,
            });
        }
        let (_, tabs) = folders
            .parked
            .iter()
            .find(|(id, _)| id.as_deref() == Some(project_id))?;
        Some(SavedEditorTabs {
            active_side: side(&tabs.active_side),
            other_side: tabs.other_side.as_ref().map(side),
            right_is_active: tabs.right_is_active,
        })
    }
}

fn saved_side(tabs: &[EditorTab], active_tab_id: Option<&str>) -> SavedEditorSide {
    let mut saved = SavedEditorSide::default();
    for tab in tabs {
        let saved_tab = match &tab.kind {
            EditorTabKind::File { resource, .. } => SavedEditorTab::File {
                resource: resource.clone(),
                place: tab.place,
            },
            EditorTabKind::Diff {
                scope: Some(GitDiffScope::File(_)),
                ..
            } => continue,
            EditorTabKind::Diff {
                resource, scope, ..
            } => SavedEditorTab::Diff {
                resource: resource.clone(),
                commit: match scope {
                    Some(GitDiffScope::Commit(oid)) => Some(oid.clone()),
                    _ => None,
                },
            },
            EditorTabKind::Settings | EditorTabKind::Welcome | EditorTabKind::Review { .. } => {
                continue;
            }
        };
        if active_tab_id == Some(tab.id.as_str()) {
            saved.active = Some(saved.tabs.len());
        }
        saved.tabs.push(saved_tab);
    }
    saved
}

fn write_editor_folders(runtime: &BackendRuntime, folders: Vec<(String, SavedEditorTabs)>) {
    for (project_id, tabs) in folders {
        if let Err(err) = runtime.settings().set_editor_open_tabs(&project_id, &tabs) {
            tracing::warn!(%err, "failed to save the open editor tabs");
        }
    }
}

use std::collections::{BTreeSet, HashSet};
use std::time::Duration;

use gpui::{Context, Task};
use sage_domain::resource::ResourceRef;
use sage_git::diff::GitDiffScope;
use sage_workbench_store::{
    EditorBufferStore as _, EditorPlace, SavedEditorSide, SavedEditorTab, SavedEditorTabs,
};

mod closed_tabs;
mod moved_files;
mod side_commands;
mod sides;
mod unsaved;

pub use self::side_commands::SideCommand;
use self::sides::EVEN_SHARE;
pub use self::sides::{EditorSideAt, ShownEditorSide, TabLanding};
pub use self::unsaved::UnsavedFiles;
use super::editor_resource_ops::editor_tab_id;
use super::{EditorTab, EditorTabKind, MAX_EDITOR_TABS, WorkbenchState};

const SAVE_DELAY: Duration = Duration::from_millis(500);
const FOLDERS_WITH_LIVE_VIEWS: usize = 3;

#[derive(Debug, Clone, Default)]
pub struct EditorSide {
    pub tabs: Vec<EditorTab>,
    pub active_tab_id: Option<String>,
}

#[derive(Debug, Default)]
struct FolderTabs {
    active_side: EditorSide,
    other_side: Option<EditorSide>,
    right_is_active: bool,
}

pub(super) struct EditorFolders {
    pub other_side: Option<EditorSide>,
    pub right_is_active: bool,
    pub left_share: f32,
    closed: Vec<EditorTab>,
    both_fit: bool,
    focus_requests: u64,
    shown: Option<String>,
    parked: Vec<(Option<String>, FolderTabs)>,
    changed: BTreeSet<String>,
    save_task: Option<Task<()>>,
    pub branch_repository: Option<String>,
}

impl Default for EditorFolders {
    fn default() -> Self {
        Self {
            other_side: None,
            right_is_active: false,
            left_share: EVEN_SHARE,
            closed: Vec::new(),
            both_fit: true,
            focus_requests: 0,
            shown: None,
            parked: Vec::new(),
            changed: BTreeSet::new(),
            branch_repository: None,
            save_task: None,
        }
    }
}

pub(super) fn close_tab_in(
    tabs: &mut Vec<EditorTab>,
    active: &mut Option<String>,
    tab_id: &str,
) -> bool {
    let Some(pos) = tabs.iter().position(|t| t.id == tab_id) else {
        return false;
    };
    tabs.remove(pos);
    if active.as_deref() == Some(tab_id) {
        *active = tabs
            .get(pos.saturating_sub(1))
            .or_else(|| tabs.first())
            .map(|t| t.id.clone());
    }
    true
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

impl FolderTabs {
    fn sides(&self) -> impl Iterator<Item = &EditorSide> {
        std::iter::once(&self.active_side).chain(&self.other_side)
    }

    fn sides_mut(&mut self) -> impl Iterator<Item = &mut EditorSide> {
        std::iter::once(&mut self.active_side).chain(&mut self.other_side)
    }

    fn tabs(&self) -> impl Iterator<Item = &EditorTab> {
        self.sides().flat_map(|side| &side.tabs)
    }
}

impl WorkbenchState {
    pub(super) fn show_active_folder_tabs(&mut self) {
        let next = self.active_project.as_ref().map(|p| p.id.clone());
        if self.editor_folders.shown == next {
            return;
        }
        let incoming = self.take_folder_tabs(next.as_deref());
        let folders = &mut self.editor_folders;
        let outgoing = FolderTabs {
            active_side: EditorSide {
                tabs: std::mem::replace(&mut self.editor_tabs, incoming.active_side.tabs),
                active_tab_id: std::mem::replace(
                    &mut self.active_editor_tab_id,
                    incoming.active_side.active_tab_id,
                ),
            },
            other_side: std::mem::replace(&mut folders.other_side, incoming.other_side),
            right_is_active: std::mem::replace(
                &mut folders.right_is_active,
                incoming.right_is_active,
            ),
        };
        let previous = std::mem::replace(&mut folders.shown, next);
        if previous.is_some() || outgoing.tabs().next().is_some() {
            folders.parked.push((previous, outgoing));
        }
    }

    fn take_folder_tabs(&mut self, project_id: Option<&str>) -> FolderTabs {
        let parked = &mut self.editor_folders.parked;
        if let Some(pos) = parked
            .iter()
            .position(|(id, _)| id.as_deref() == project_id)
        {
            return parked.remove(pos).1;
        }
        let Some(project_id) = project_id else {
            return FolderTabs::default();
        };
        let saved = self.runtime.settings().editor_open_tabs(project_id);
        let saved = saved.unwrap_or_else(|err| {
            tracing::warn!(%err, "failed to read the open editor tabs");
            None
        });
        let saved = saved.unwrap_or_default();
        let unsaved = self.runtime.database().unsaved_editor_files(project_id);
        let unsaved = unsaved.unwrap_or_else(|err| {
            tracing::warn!(%err, "failed to read the unsaved files");
            Vec::new()
        });
        let mut tabs = FolderTabs {
            active_side: self.restored_side(project_id, saved.active_side, &unsaved),
            other_side: saved
                .other_side
                .map(|side| self.restored_side(project_id, side, &unsaved)),
            right_is_active: saved.right_is_active,
        };
        let lost: Vec<_> = unsaved
            .into_iter()
            .filter(|file| self.is_root_of_active_project(file))
            .map(|file| self.restored_file(project_id, file, EditorPlace::default(), true))
            .filter(|lost| tabs.tabs().all(|tab| tab.id != lost.id))
            .collect();
        let side = &mut tabs.active_side;
        side.tabs.extend(lost);
        if side.active_tab_id.is_none() {
            side.active_tab_id = side.tabs.first().map(|tab| tab.id.clone());
        }
        tabs.drop_empty_side();
        tabs
    }

    fn restored_file(
        &self,
        project_id: &str,
        resource: ResourceRef,
        place: EditorPlace,
        dirty: bool,
    ) -> EditorTab {
        EditorTab {
            id: editor_tab_id("file", project_id, &resource).0,
            title: self.disambiguated_tab_title(&resource, false),
            kind: EditorTabKind::File {
                project_id: project_id.to_owned(),
                resource,
                dirty,
            },
            place,
        }
    }

    fn restored_side(
        &self,
        project_id: &str,
        saved: SavedEditorSide,
        unsaved: &[ResourceRef],
    ) -> EditorSide {
        let active = saved.active;
        let mut side = EditorSide::default();
        for (index, tab) in saved.tabs.into_iter().take(MAX_EDITOR_TABS).enumerate() {
            let tab = match tab {
                SavedEditorTab::File { resource, place } => {
                    if !self.is_root_of_active_project(&resource) {
                        continue;
                    }
                    let dirty = unsaved.contains(&resource);
                    self.restored_file(project_id, resource, place, dirty)
                }
                SavedEditorTab::Diff { resource, commit } => {
                    if !self.is_root_of_active_project(&resource) {
                        continue;
                    }
                    let scope = commit.map(GitDiffScope::Commit);
                    self.changes_tab(project_id.to_owned(), resource, scope)
                }
            };
            if active == Some(index) {
                side.active_tab_id = Some(tab.id.clone());
            }
            side.tabs.push(tab);
        }
        side.active_tab_id = side
            .active_tab_id
            .or_else(|| side.tabs.first().map(|t| t.id.clone()));
        side
    }

    fn is_root_of_active_project(&self, resource: &ResourceRef) -> bool {
        self.active_project
            .as_ref()
            .is_some_and(|p| p.roots.iter().any(|r| r.id == resource.root_id))
    }

    pub(crate) fn editor_tabs_with_live_views(
        &self,
        unfinished: &HashSet<String>,
    ) -> HashSet<(EditorSideAt, String)> {
        let parked = &self.editor_folders.parked;
        let first_recent = parked.len().saturating_sub(FOLDERS_WITH_LIVE_VIEWS);
        let asleep: HashSet<&str> = parked[..first_recent]
            .iter()
            .flat_map(|(_, tabs)| tabs.tabs())
            .filter(|tab| !tab.is_unsaved() && !matches!(tab.kind, EditorTabKind::Settings))
            .map(|tab| tab.id.as_str())
            .filter(|tab_id| !unfinished.contains(*tab_id))
            .collect();
        self.every_editor_tab_by_side()
            .filter(|(_, tab)| !asleep.contains(tab.id.as_str()))
            .map(|(at, tab)| (at, tab.id.clone()))
            .collect()
    }

    pub fn close_editor_tab(&mut self, tab_id: &str, cx: &mut Context<Self>) {
        if self.remove_editor_tab(tab_id) {
            self.end_review_out_of_sight();
            self.save_editor_tabs_soon(cx);
            cx.notify();
        }
    }

    pub(super) fn remove_editor_tab(&mut self, tab_id: &str) -> bool {
        let folders = &mut self.editor_folders;
        let mut closed = close_tab_in(
            &mut self.editor_tabs,
            &mut self.active_editor_tab_id,
            tab_id,
        );
        if let Some(side) = &mut folders.other_side {
            closed |= close_tab_in(&mut side.tabs, &mut side.active_tab_id, tab_id);
        }
        for (project_id, tabs) in &mut folders.parked {
            for side in tabs.sides_mut() {
                if close_tab_in(&mut side.tabs, &mut side.active_tab_id, tab_id) {
                    folders.changed.extend(project_id.clone());
                    closed = true;
                }
            }
            tabs.drop_empty_side();
        }
        if closed {
            self.drop_empty_editor_side();
        }
        closed
    }

    pub(crate) fn editor_place(&self, at: EditorSideAt, tab_id: &str) -> Option<EditorPlace> {
        self.every_editor_tab_by_side()
            .find(|(side, tab)| *side == at && tab.id == tab_id)
            .map(|(_, tab)| tab.place)
    }

    pub(crate) fn record_editor_place(
        &mut self,
        at: EditorSideAt,
        tab_id: &str,
        place: EditorPlace,
        cx: &mut Context<Self>,
    ) {
        let moved = self
            .every_editor_tab_by_side_mut()
            .find(|(side, tab)| *side == at && tab.id == tab_id && tab.place != place)
            .map(|(_, tab)| {
                tab.place = place;
                tab.kind.project_resource().map(|(id, _)| id.to_owned())
            });
        if let Some(Some(project_id)) = moved {
            self.editor_folders.changed.insert(project_id);
            self.start_editor_tabs_save(cx);
        }
    }

    pub(super) fn save_editor_tabs_soon(&mut self, cx: &mut Context<Self>) {
        let shown = self.editor_folders.shown.clone();
        self.editor_folders.changed.extend(shown);
        self.start_editor_tabs_save(cx);
    }

    fn start_editor_tabs_save(&mut self, cx: &mut Context<Self>) {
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

    pub(super) fn forget_folder_tabs(&mut self, project_id: &str) {
        let folders = &mut self.editor_folders;
        folders
            .parked
            .retain(|(id, _)| id.as_deref() != Some(project_id));
        folders.changed.remove(project_id);
        if folders.shown.as_deref() == Some(project_id) {
            folders.shown = None;
            folders.other_side = None;
            self.editor_tabs.clear();
            self.active_editor_tab_id = None;
        }
        let settings = self.runtime.settings();
        let forgotten = settings
            .clear_editor_open_tabs(project_id)
            .and_then(|()| settings.clear_project_editor_settings(project_id));
        if let Err(err) = forgotten {
            tracing::warn!(%err, "failed to forget the Editor of a removed project");
        }
    }
}

fn write_editor_folders(
    runtime: &crate::runtime::BackendRuntime,
    folders: Vec<(String, SavedEditorTabs)>,
) {
    for (project_id, tabs) in folders {
        if let Err(err) = runtime.settings().set_editor_open_tabs(&project_id, &tabs) {
            tracing::warn!(%err, "failed to save the open editor tabs");
        }
    }
}

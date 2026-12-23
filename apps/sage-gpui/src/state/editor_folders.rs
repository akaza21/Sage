//! The open Editor tabs of each folder. The shown folder's active side lives in
//! `WorkbenchState::editor_tabs`; everything else waits here until it is shown again.

use std::collections::{BTreeSet, HashSet};
use std::time::Duration;

use gpui::{Context, Task};
use sage_domain::resource::ResourceRef;
use sage_workbench_store::{EditorPlace, SavedEditorSide, SavedEditorTab, SavedEditorTabs};

mod unsaved;

pub use self::unsaved::UnsavedFiles;
use self::unsaved::is_unsaved;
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

#[derive(Default)]
pub(super) struct EditorFolders {
    pub other_side: Option<EditorSide>,
    pub right_is_active: bool,
    shown: Option<String>,
    /// Folders not shown now, the least recently shown first.
    parked: Vec<(Option<String>, FolderTabs)>,
    changed: BTreeSet<String>,
    save_task: Option<Task<()>>,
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
    SavedEditorSide {
        tabs: tabs
            .iter()
            .map(|tab| match &tab.kind {
                EditorTabKind::File { resource, .. } => SavedEditorTab::File {
                    resource: resource.clone(),
                    place: tab.place,
                },
                EditorTabKind::Diff { resource, .. } => SavedEditorTab::Diff {
                    resource: resource.clone(),
                },
                EditorTabKind::Settings => SavedEditorTab::Settings,
            })
            .collect(),
        active: tabs
            .iter()
            .position(|t| Some(t.id.as_str()) == active_tab_id),
    }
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
    /// Shows the tabs of the project that is active now and keeps those of the previous one.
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
        match self.runtime.settings().editor_open_tabs(project_id) {
            Ok(saved) => saved.map_or_else(FolderTabs::default, |saved| FolderTabs {
                active_side: self.restored_side(project_id, saved.active_side),
                other_side: saved
                    .other_side
                    .map(|side| self.restored_side(project_id, side))
                    .filter(|side| !side.tabs.is_empty()),
                right_is_active: saved.right_is_active,
            }),
            Err(err) => {
                tracing::warn!(%err, "failed to read the open editor tabs");
                FolderTabs::default()
            }
        }
    }

    fn restored_side(&self, project_id: &str, saved: SavedEditorSide) -> EditorSide {
        let active = saved.active;
        let mut side = EditorSide::default();
        for (index, tab) in saved.tabs.into_iter().take(MAX_EDITOR_TABS).enumerate() {
            let tab = match tab {
                SavedEditorTab::File { resource, place } => {
                    if !self.is_root_of_active_project(&resource) {
                        continue;
                    }
                    EditorTab {
                        id: editor_tab_id("file", project_id, &resource).0,
                        title: self.disambiguated_tab_title(&resource, false),
                        kind: EditorTabKind::File {
                            project_id: project_id.to_owned(),
                            resource,
                            dirty: false,
                        },
                        place,
                    }
                }
                SavedEditorTab::Diff { resource } => {
                    if !self.is_root_of_active_project(&resource) {
                        continue;
                    }
                    EditorTab {
                        id: editor_tab_id("diff", project_id, &resource).0,
                        title: self.disambiguated_tab_title(&resource, true),
                        kind: EditorTabKind::Diff {
                            project_id: project_id.to_owned(),
                            resource,
                        },
                        place: EditorPlace::default(),
                    }
                }
                SavedEditorTab::Settings => EditorTab::settings(),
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

    pub(super) fn every_editor_tab(&self) -> impl Iterator<Item = &EditorTab> {
        let folders = &self.editor_folders;
        self.editor_tabs
            .iter()
            .chain(folders.other_side.iter().flat_map(|side| &side.tabs))
            .chain(folders.parked.iter().flat_map(|(_, tabs)| tabs.tabs()))
    }

    pub(crate) fn every_editor_tab_mut(&mut self) -> impl Iterator<Item = &mut EditorTab> {
        let folders = &mut self.editor_folders;
        self.editor_tabs
            .iter_mut()
            .chain(
                folders
                    .other_side
                    .iter_mut()
                    .flat_map(|side| &mut side.tabs),
            )
            .chain(
                folders
                    .parked
                    .iter_mut()
                    .flat_map(|(_, tabs)| tabs.sides_mut().flat_map(|side| &mut side.tabs)),
            )
    }

    /// Tabs whose view must stay alive: the shown folder, the last few others, and unsaved files.
    pub(crate) fn editor_tabs_with_live_views(&self) -> HashSet<String> {
        let parked = &self.editor_folders.parked;
        let first_recent = parked.len().saturating_sub(FOLDERS_WITH_LIVE_VIEWS);
        let asleep: HashSet<&str> = parked[..first_recent]
            .iter()
            .flat_map(|(_, tabs)| tabs.tabs())
            .filter(|tab| !is_unsaved(tab) && !matches!(tab.kind, EditorTabKind::Settings))
            .map(|tab| tab.id.as_str())
            .collect();
        self.every_editor_tab()
            .filter(|tab| !asleep.contains(tab.id.as_str()))
            .map(|tab| tab.id.clone())
            .collect()
    }

    pub fn close_editor_tab(&mut self, tab_id: &str, cx: &mut Context<Self>) {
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
        }
        if closed {
            self.save_editor_tabs_soon(cx);
            cx.notify();
        }
    }

    pub(crate) fn editor_place(&self, tab_id: &str) -> Option<EditorPlace> {
        self.every_editor_tab()
            .find(|tab| tab.id == tab_id)
            .map(|tab| tab.place)
    }

    pub(crate) fn record_editor_place(
        &mut self,
        tab_id: &str,
        place: EditorPlace,
        cx: &mut Context<Self>,
    ) {
        let moved = self
            .every_editor_tab_mut()
            .find(|tab| tab.id == tab_id && tab.place != place)
            .map(|tab| {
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

    /// Writes tab changes that still wait for their delay. Called when Sage quits.
    pub fn flush_editor_tabs(&mut self) {
        let folders = self.take_changed_editor_folders();
        write_editor_folders(&self.runtime, folders);
    }

    fn take_changed_editor_folders(&mut self) -> Vec<(String, SavedEditorTabs)> {
        std::mem::take(&mut self.editor_folders.changed)
            .into_iter()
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
        if let Err(err) = self.runtime.settings().clear_editor_open_tabs(project_id) {
            tracing::warn!(%err, "failed to forget the open editor tabs");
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

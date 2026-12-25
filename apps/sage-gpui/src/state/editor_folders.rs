use std::collections::{BTreeSet, HashSet};

use gpui::{Context, Task};
use sage_domain::resource::ResourceRef;
use sage_workbench_store::{EditorPlace, SavedEditorSide, SavedEditorTab, SavedEditorTabs};

mod closed_tabs;
mod moved_files;
mod saving;
mod side_commands;
mod sides;
mod unsaved;

pub use self::side_commands::SideCommand;
use self::sides::EVEN_SHARE;
pub use self::sides::{EditorSideAt, ShownEditorSide, TabLanding};
pub use self::unsaved::UnsavedFiles;
use super::editor_resource_ops::editor_tab_id;
use super::{Comparison, EditorTab, EditorTabKind, MAX_EDITOR_TABS, WorkbenchState};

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
    pub moved_tab_id: Option<String>,
    closed: Vec<EditorTab>,
    both_fit: bool,
    focus_requests: u64,
    pub opened_again: Option<String>,
    shown: Option<String>,
    parked: Vec<(Option<String>, FolderTabs)>,
    changed: BTreeSet<String>,
    save_task: Option<Task<()>>,
    pub branch_repository: Option<String>,
    lost_at_quit: HashSet<String>,
    park_unsaved_gen: u64,
}

impl Default for EditorFolders {
    fn default() -> Self {
        Self {
            other_side: None,
            right_is_active: false,
            left_share: EVEN_SHARE,
            moved_tab_id: None,
            closed: Vec::new(),
            both_fit: true,
            focus_requests: 0,
            opened_again: None,
            shown: None,
            parked: Vec::new(),
            changed: BTreeSet::new(),
            branch_repository: None,
            save_task: None,
            lost_at_quit: HashSet::new(),
            park_unsaved_gen: 0,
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

    pub(super) fn park_folders_with_unsaved_text(&mut self) {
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
    }

    fn needs_unsaved_park(&self, id: &str) -> bool {
        let folders = &self.editor_folders;
        let known = folders.shown.as_deref() == Some(id)
            || folders.parked.iter().any(|(p, _)| p.as_deref() == Some(id));
        !known && self.projects.iter().any(|p| p.id == id)
    }

    pub(super) fn park_folders_with_unsaved_text_async(&mut self, cx: &mut Context<Self>) {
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
                    cx.notify();
                }
            });
        })
        .detach();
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
        let (saved, unsaved, root_ids) = self.runtime.load_folder_tabs_data(project_id);
        self.build_folder_tabs(project_id, saved, unsaved, &root_ids)
    }

    fn build_folder_tabs(
        &self,
        project_id: &str,
        saved: SavedEditorTabs,
        unsaved: Vec<ResourceRef>,
        root_ids: &HashSet<String>,
    ) -> FolderTabs {
        let mut tabs = FolderTabs {
            active_side: self.restored_side(project_id, saved.active_side, &unsaved, root_ids),
            other_side: saved
                .other_side
                .map(|s| self.restored_side(project_id, s, &unsaved, root_ids)),
            right_is_active: saved.right_is_active,
        };
        let lost: Vec<_> = unsaved
            .into_iter()
            .filter(|file| self.is_root_of(project_id, file, root_ids))
            .map(|file| self.restored_file(project_id, file, EditorPlace::default(), true))
            .filter(|lost| tabs.tabs().all(|tab| tab.id != lost.id))
            .collect();
        let side = &mut tabs.active_side;
        side.tabs.extend(lost);
        side.active_tab_id = side
            .active_tab_id
            .take()
            .or_else(|| side.tabs.first().map(|t| t.id.clone()));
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
        root_ids: &HashSet<String>,
    ) -> EditorSide {
        let mut side = EditorSide::default();
        for (index, tab) in saved.tabs.into_iter().take(MAX_EDITOR_TABS).enumerate() {
            let tab = match tab {
                SavedEditorTab::File { resource, place }
                    if self.is_root_of(project_id, &resource, root_ids) =>
                {
                    self.restored_file(
                        project_id,
                        resource.clone(),
                        place,
                        unsaved.contains(&resource),
                    )
                }
                SavedEditorTab::Diff {
                    resource,
                    committed,
                } if self.is_root_of(project_id, &resource, root_ids) => self.changes_tab(
                    project_id.to_owned(),
                    resource,
                    committed.map(Comparison::Committed),
                ),
                _ => continue,
            };
            if saved.active == Some(index) {
                side.active_tab_id = Some(tab.id.clone());
            }
            side.tabs.push(tab);
        }
        side.active_tab_id = side
            .active_tab_id
            .or_else(|| side.tabs.first().map(|t| t.id.clone()));
        side
    }

    fn is_root_of(
        &self,
        project_id: &str,
        resource: &ResourceRef,
        root_ids: &HashSet<String>,
    ) -> bool {
        self.active_project
            .as_ref()
            .filter(|project| project.id == project_id)
            .map_or_else(
                || root_ids.contains(&resource.root_id),
                |project| project.roots.iter().any(|root| root.id == resource.root_id),
            )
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

    pub(super) fn forget_folder_tabs(&mut self, project_id: &str) {
        let folders = &mut self.editor_folders;
        folders
            .parked
            .retain(|(id, _)| id.as_deref() != Some(project_id));
        folders.changed.remove(project_id);
        self.editor_setting_layers.project_cache.remove(project_id);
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

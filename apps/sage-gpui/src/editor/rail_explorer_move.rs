use gpui::{AppContext as _, Context, DragMoveEvent, Entity};
use sage_domain::resource::ResourceRef;

use crate::state::WorkbenchState;
use crate::ui::toast;

use super::rail::{EditorRail, EditorRailEvent, MovedFile, project_and_runtime};
use super::rail_explorer::{ExplorerState, FolderLanding};
use super::rail_explorer_crud::refuse_if_dirty;
use super::tab_drag::EditorDrag;

pub(super) fn folder_of(file: &ResourceRef) -> ResourceRef {
    let path = &file.relative_path;
    ResourceRef {
        root_id: file.root_id.clone(),
        relative_path: path
            .rsplit_once('/')
            .map_or("", |(parent, _)| parent)
            .to_owned(),
    }
}

impl EditorRail {
    pub(super) fn file_moved(
        &mut self,
        project_id: &str,
        from: &ResourceRef,
        to: &ResourceRef,
        cx: &mut Context<Self>,
    ) {
        cx.emit(EditorRailEvent::FileMoved(MovedFile {
            project_id: project_id.to_owned(),
            from: from.clone(),
            to: to.clone(),
        }));
        self.state.update(cx, |state, cx| {
            state.follow_moved_file(project_id, from, to, cx);
        });
    }
}

impl ExplorerState {
    pub(super) fn is_landing_on(&self, folder: &ResourceRef) -> bool {
        self.landing
            .as_ref()
            .is_some_and(|landing| landing.moves && landing.folder == *folder)
    }

    fn land_on(&mut self, folder: ResourceRef, file: &ResourceRef, cx: &mut Context<EditorRail>) {
        self.landing = Some(FolderLanding {
            moves: file.root_id == folder.root_id && folder_of(file) != folder,
            folder,
        });
        cx.notify();
    }

    pub(super) fn drag_over_files(
        &mut self,
        event: &DragMoveEvent<EditorDrag>,
        cx: &mut Context<EditorRail>,
    ) {
        self.landing = None;
        if let EditorDrag::File(file) = event.drag(cx)
            && event.bounds.contains(&event.event.position)
        {
            let top = ResourceRef {
                root_id: file.root_id.clone(),
                relative_path: String::new(),
            };
            self.land_on(top, &file.clone(), cx);
        }
        cx.notify();
    }

    pub(super) fn drag_over_row(
        &mut self,
        folder: &ResourceRef,
        event: &DragMoveEvent<EditorDrag>,
        cx: &mut Context<EditorRail>,
    ) {
        if let EditorDrag::File(file) = event.drag(cx)
            && self.landing.is_some()
            && event.bounds.contains(&event.event.position)
        {
            self.land_on(folder.clone(), &file.clone(), cx);
        }
    }

    pub(super) fn drop_on_files(
        &mut self,
        state: &Entity<WorkbenchState>,
        drag: &EditorDrag,
        cx: &mut Context<EditorRail>,
    ) {
        if let Some(landing) = self.landing.take()
            && let EditorDrag::File(file) = drag
        {
            self.move_file(state, file.clone(), landing.folder, cx);
        }
    }

    pub(super) fn cut_selected(&mut self, cx: &mut Context<EditorRail>) {
        let selected = self.selected_resource.clone();
        self.cut_file = selected.filter(|selected| !self.tree.is_dir(selected));
        cx.notify();
    }

    pub(super) fn paste(&mut self, state: &Entity<WorkbenchState>, cx: &mut Context<EditorRail>) {
        if let Some(folder) = self.resolve_create_parent(state, cx)
            && let Some(file) = self.cut_file.take()
        {
            self.move_file(state, file, folder, cx);
        }
    }

    fn move_file(
        &mut self,
        state: &Entity<WorkbenchState>,
        file: ResourceRef,
        folder: ResourceRef,
        cx: &mut Context<EditorRail>,
    ) {
        cx.notify();
        if self.crud_busy || folder_of(&file) == folder {
            return;
        }
        if file.root_id != folder.root_id {
            let message = "A file can only move inside its own project folder.";
            toast(state, message, true, cx);
            return;
        }
        let Some((project_id, runtime)) = project_and_runtime(state, cx) else {
            return;
        };
        if refuse_if_dirty(state, &project_id, &file, "moving it", cx) {
            return;
        }
        self.crud_busy = true;
        self.crud_task = Some(cx.spawn(async move |rail, cx| {
            let (moving, from, project) = (runtime, file.clone(), project_id.clone());
            let moved = cx
                .background_spawn(
                    async move { moving.move_workspace_file(&project, &from, &folder) },
                )
                .await;
            let _ = rail.update(cx, |rail, cx| {
                rail.explorer.crud_busy = false;
                rail.explorer.crud_task = None;
                match moved {
                    Ok(target) => {
                        rail.file_moved(&project_id, &file, &target, cx);
                        if rail.explorer.tree.project_id() == Some(project_id.as_str()) {
                            rail.explorer.reveal(&rail.state, &target, cx);
                            rail.explorer.selected_resource = Some(target);
                        }
                    }
                    Err(error) => {
                        let message = format!(
                            "Could not move {}: {}",
                            file.relative_path,
                            error.public_message()
                        );
                        toast(&rail.state, message, true, cx);
                    }
                }
                cx.notify();
            });
        }));
    }
}

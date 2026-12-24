use std::time::Duration;

use gpui::{
    AppContext as _, Context, DragMoveEvent, Entity, MouseButton, MouseMoveEvent, PlatformInput,
    Window, point, px,
};
use sage_core::error::AppResult;
use sage_domain::resource::ResourceRef;

use crate::file_actions::full_path;
use crate::state::{Comparison, WorkbenchState};
use crate::ui::toast;

use super::code_document::MovedFile;
use super::rail::{EditorRail, EditorRailEvent, project_and_runtime};
use super::rail_explorer::{ExplorerState, FolderLanding, HeldFile};
use super::rail_explorer_crud::refuse_if_dirty;
use super::rail_git_graph::ROW_HEIGHT;
use super::tab_drag::EditorDrag;

const SCROLL_PAUSE: Duration = Duration::from_millis(60);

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
    pub(super) fn compare_with_selected(&mut self, file: &ResourceRef, cx: &mut Context<Self>) {
        if let Some((project_id, _)) = project_and_runtime(&self.state, cx)
            && let Some(original) = &self.explorer.file_to_compare
            && let Some(original) = full_path(&self.state, &project_id, original, cx)
        {
            let compared = Some(Comparison::File(original));
            self.state.update(cx, |state, cx| {
                state.open_changes_tab(project_id, file.clone(), compared, cx);
            });
        }
    }

    pub(super) fn entry_moved(
        &mut self,
        project_id: &str,
        from: &ResourceRef,
        to: &ResourceRef,
        cx: &mut Context<Self>,
    ) {
        let state = self.state.read(cx);
        let mut moved = state.open_files_moved_with(project_id, from, to);
        moved.insert(from.clone(), to.clone());
        for (from, to) in moved.clone() {
            cx.emit(EditorRailEvent::FileMoved(MovedFile {
                project_id: project_id.to_owned(),
                from,
                to,
            }));
        }
        self.state.update(cx, |state, cx| {
            for (from, to) in &moved {
                state.follow_moved_file(project_id, from, to, cx);
            }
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
        window: &Window,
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
            self.scroll_at_edge(event, window, cx);
        }
        cx.notify();
    }

    fn scroll_at_edge(
        &mut self,
        event: &DragMoveEvent<EditorDrag>,
        window: &Window,
        cx: &mut Context<EditorRail>,
    ) {
        let (pointer, bounds) = (event.event.position.y, event.bounds);
        let row = px(ROW_HEIGHT);
        let step = if pointer < bounds.top() + row {
            row
        } else if pointer > bounds.bottom() - row {
            -row
        } else {
            return;
        };
        let scroll = self.scroll.0.borrow().base_handle.clone();
        let now = scroll.offset();
        let top = (now.y + step).clamp(-scroll.max_offset().y, px(0.0));
        if self.next_scroll.is_some() || top == now.y {
            return;
        }
        scroll.set_offset(point(now.x, top));
        self.next_scroll = Some(cx.spawn_in(window, async move |rail, cx| {
            cx.background_executor().timer(SCROLL_PAUSE).await;
            let _ = rail.update(cx, |rail, _| rail.explorer.next_scroll = None);
            let _ = cx.update(|window, cx| {
                if cx.has_active_drag() {
                    let pointer_stays = MouseMoveEvent {
                        position: window.mouse_position(),
                        pressed_button: Some(MouseButton::Left),
                        modifiers: window.modifiers(),
                    };
                    window.dispatch_event(PlatformInput::MouseMove(pointer_stays), cx);
                }
            });
        }));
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

    pub(super) fn hold_selected(&mut self, is_copy: bool, cx: &mut Context<EditorRail>) {
        let selected = self.selected_resource.clone();
        let file = selected.filter(|selected| !self.tree.is_dir(selected));
        self.held_file = file.map(|file| HeldFile { file, is_copy });
        cx.notify();
    }

    pub(super) fn paste(&mut self, state: &Entity<WorkbenchState>, cx: &mut Context<EditorRail>) {
        if let Some(folder) = self.resolve_create_parent(state, cx)
            && let Some(held) = &self.held_file
        {
            let file = held.file.clone();
            if held.is_copy {
                self.copy_file(state, file, folder, cx);
            } else {
                self.held_file = None;
                self.move_file(state, file, folder, cx);
            }
        }
    }

    fn copy_file(
        &mut self,
        state: &Entity<WorkbenchState>,
        file: ResourceRef,
        folder: ResourceRef,
        cx: &mut Context<EditorRail>,
    ) {
        let Some((project_id, runtime)) = project_and_runtime(state, cx) else {
            return;
        };
        let (project, from) = (project_id.clone(), file.clone());
        let copying = move || runtime.copy_workspace_file(&project, &from, &folder);
        self.place_file("copy", project_id, file, copying, |_, _, _, _, _| {}, cx);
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
        let (project, from) = (project_id.clone(), file.clone());
        let moving = move || runtime.move_workspace_file(&project, &from, &folder);
        self.place_file(
            "move",
            project_id,
            file,
            moving,
            EditorRail::entry_moved,
            cx,
        );
    }

    fn place_file(
        &mut self,
        verb: &'static str,
        project_id: String,
        file: ResourceRef,
        place: impl FnOnce() -> AppResult<ResourceRef> + Send + 'static,
        placed: fn(&mut EditorRail, &str, &ResourceRef, &ResourceRef, &mut Context<EditorRail>),
        cx: &mut Context<EditorRail>,
    ) {
        if self.crud_busy {
            return;
        }
        self.crud_busy = true;
        self.crud_task = Some(cx.spawn(async move |rail, cx| {
            let result = cx.background_spawn(async move { place() }).await;
            let _ = rail.update(cx, |rail, cx| {
                rail.explorer.crud_busy = false;
                rail.explorer.crud_task = None;
                match result {
                    Ok(target) => {
                        placed(rail, &project_id, &file, &target, cx);
                        if rail.explorer.tree.project_id() == Some(project_id.as_str()) {
                            rail.explorer.reveal(&rail.state, &target, cx);
                            rail.explorer.selected_resource = Some(target);
                        }
                    }
                    Err(error) => {
                        let (path, error) = (&file.relative_path, error.public_message());
                        let message = format!("Could not {verb} {path}: {error}");
                        toast(&rail.state, message, true, cx);
                    }
                }
                cx.notify();
            });
        }));
    }
}

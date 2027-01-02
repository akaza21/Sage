use std::time::Duration;

use gpui::{Context, DragMoveEvent, MouseButton, MouseMoveEvent, PlatformInput, Window, point, px};
use sage_domain::resource::ResourceRef;
use sage_host_protocol::id::RemotePath;

use sage_gpui_core::file_actions::{full_path, with_remote_full_path};
use sage_gpui_core::state::Comparison;
use sage_gpui_core::ui::toast;

use super::code_document::MovedFile;
use super::rail::{EditorRail, EditorRailEvent, project_and_runtime};
use super::rail_explorer::{ExplorerState, FolderLanding, HeldFile};
use super::rail_rows::ROW_HEIGHT;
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

pub(super) fn top_folder(root_id: &str) -> ResourceRef {
    ResourceRef {
        root_id: root_id.to_owned(),
        relative_path: String::new(),
    }
}

impl EditorRail {
    pub(super) fn compare_with_selected(&mut self, file: &ResourceRef, cx: &mut Context<Self>) {
        let Some((project_id, _)) = project_and_runtime(&self.state, cx) else {
            return;
        };
        let Some(original) = &self.explorer.file_to_compare else {
            return;
        };
        let host_id = self.state.read(cx).active_host_id();
        if host_id.is_remote() {
            let (state, file) = (self.state.clone(), file.clone());
            let project = project_id.clone();
            with_remote_full_path(&self.state, &project, original, cx, move |path, cx| {
                state.update(cx, |state, cx| match RemotePath::new(path) {
                    Ok(path) => {
                        let compared = Some(Comparison::remote_file(host_id, path));
                        state.open_changes_tab(project_id, file, compared, cx);
                    }
                    Err(error) => state.push_toast(error.to_string(), true),
                });
            });
        } else if let Some(original) = full_path(&self.state, &project_id, original, cx) {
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
            self.land_on(top_folder(&file.root_id), &file.clone(), cx);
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

    pub(super) fn hold_selected(&mut self, is_copy: bool, cx: &mut Context<EditorRail>) {
        let selected = self.selected_resource.clone();
        let file = selected.filter(|selected| !self.tree.is_dir(selected));
        self.held_file = file.map(|file| HeldFile { file, is_copy });
        cx.notify();
    }
}

impl EditorRail {
    pub(super) fn drop_on_files(&mut self, drag: &EditorDrag, cx: &mut Context<Self>) {
        if let Some(landing) = self.explorer.landing.take()
            && let EditorDrag::File(file) = drag
        {
            self.move_file(file.clone(), landing.folder, cx);
        }
    }

    pub(super) fn paste(&mut self, cx: &mut Context<Self>) {
        let Some(folder) = self.explorer.resolve_create_parent(&self.state, cx) else {
            return;
        };
        let held = &mut self.explorer.held_file;
        if let Some(cut) = held.take_if(|held| !held.is_copy) {
            self.move_file(cut.file, folder, cx);
        } else if let Some(held) = held {
            let (file, copied) = (held.file.clone(), held.file.clone());
            self.run_file_work(
                move |runtime, project| runtime.copy_workspace_file(project, &copied, &folder),
                move |rail, project, placed, cx| {
                    rail.show_placed("copy", project, &file, placed, cx)
                },
                cx,
            );
        }
    }

    fn move_file(&mut self, file: ResourceRef, folder: ResourceRef, cx: &mut Context<Self>) {
        cx.notify();
        if self.explorer.crud_busy || folder_of(&file) == folder {
            return;
        }
        if file.root_id != folder.root_id {
            let message = "A file can only move inside its own project folder.";
            return toast(&self.state, message, true, cx);
        }
        if self.refuse_open_text(&file, "moving it", cx) {
            return;
        }
        let from = file.clone();
        self.run_file_work(
            move |runtime, project| runtime.move_workspace_file(project, &from, &folder),
            move |rail, project, placed, cx| {
                if let Ok(target) = &placed {
                    rail.entry_moved(project, &file, target, cx);
                }
                rail.show_placed("move", project, &file, placed, cx);
            },
            cx,
        );
    }

    fn show_placed(
        &mut self,
        verb: &str,
        project_id: &str,
        file: &ResourceRef,
        placed: Result<ResourceRef, String>,
        cx: &mut Context<Self>,
    ) {
        match placed {
            Ok(target) if self.shows_files_of(project_id) => {
                self.explorer.reveal(&self.state, &target, cx);
                self.explorer.selected_resource = Some(target);
            }
            Ok(_) => {}
            Err(error) => {
                let words = format!("Could not {verb} {}: {error}", file.relative_path);
                toast(&self.state, words, true, cx);
            }
        }
    }
}

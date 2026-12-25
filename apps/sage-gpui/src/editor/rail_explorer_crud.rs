//! Explorer CRUD actions (New File, New Folder, Rename, Move to Trash) via `sage-workspace`.

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, Focusable as _, FontWeight, Window, div,
    prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Input;
use gpui_component::{Disableable as _, Icon, IconName, Sizable as _, h_flex, v_flex};
use sage_core::error::AppResult;
use sage_domain::resource::ResourceRef;
use sage_workspace::resource_trash::TRASH_NAME;

use crate::runtime::BackendRuntime;
use crate::state::WorkbenchState;
use crate::theme::SagePalette;

use super::rail::{EditorRail, project_and_runtime};
use super::rail_explorer::{ExplorerCrudMode, ExplorerState};
use crate::ui::{ButtonTone, Dialog, dialog_over_window, toast};

impl ExplorerState {
    pub(super) fn sync_crud_input(&mut self, window: &mut Window, cx: &mut Context<EditorRail>) {
        if let Some(val) = self.pending_crud_value.take() {
            self.crud_input
                .update(cx, |i, cx| i.set_value(val, window, cx));
        }
        if self.focus_crud_pending {
            self.focus_crud_pending = false;
            self.crud_input.update(cx, |i, cx| i.focus(window, cx));
        }
        if self.crud_mode.is_none() && self.crud_input.focus_handle(cx).is_focused(window) {
            window.focus(&self.focus, cx);
        }
    }

    pub(super) fn start_new_file(
        &mut self,
        state: &Entity<WorkbenchState>,
        cx: &mut Context<EditorRail>,
    ) {
        if let Some(parent) = self.resolve_create_parent(state, cx) {
            self.start_crud(ExplorerCrudMode::NewFile(parent), String::new(), cx);
        }
    }

    pub(super) fn start_new_folder(
        &mut self,
        state: &Entity<WorkbenchState>,
        cx: &mut Context<EditorRail>,
    ) {
        if let Some(parent) = self.resolve_create_parent(state, cx) {
            self.start_crud(ExplorerCrudMode::NewFolder(parent), String::new(), cx);
        }
    }

    pub(super) fn start_rename(
        &mut self,
        res: ResourceRef,
        current_name: String,
        cx: &mut Context<EditorRail>,
    ) {
        self.start_crud(ExplorerCrudMode::Rename(res), current_name, cx);
    }

    fn start_crud(&mut self, mode: ExplorerCrudMode, name: String, cx: &mut Context<EditorRail>) {
        self.confirm_trash = None;
        self.crud_mode = Some(mode);
        self.pending_crud_value = Some(name);
        self.focus_crud_pending = true;
        cx.notify();
    }

    pub(super) fn cancel_crud(&mut self, cx: &mut Context<EditorRail>) {
        self.crud_mode = None;
        self.confirm_trash = None;
        cx.notify();
    }

    pub(super) fn render_crud_banner(
        &self,
        p: SagePalette,
        cx: &mut Context<EditorRail>,
    ) -> Option<AnyElement> {
        let (title, btn_label) = match self.crud_mode.as_ref()? {
            ExplorerCrudMode::NewFile(parent) => {
                (format!("New file in {}", dir_display(parent)), "Create")
            }
            ExplorerCrudMode::NewFolder(parent) => {
                (format!("New folder in {}", dir_display(parent)), "Create")
            }
            ExplorerCrudMode::Rename(src) => (format!("Rename {}", src.relative_path), "Rename"),
        };
        Some(
            v_flex()
                .mx_2()
                .my_1()
                .p_2()
                .gap_1()
                .rounded(px(6.0))
                .bg(p.subcard)
                .border_1()
                .border_color(p.hairline_strong)
                .child(
                    div()
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text_secondary)
                        .truncate()
                        .child(title),
                )
                .child(Input::new(&self.crud_input).xsmall())
                .child(
                    h_flex()
                        .gap_1()
                        .child(
                            Button::new("exp-crud-submit")
                                .xsmall()
                                .primary()
                                .disabled(self.crud_busy)
                                .label(btn_label)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.submit_crud(cx);
                                })),
                        )
                        .child(
                            Button::new("exp-crud-cancel")
                                .xsmall()
                                .ghost()
                                .label("Cancel")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.explorer.cancel_crud(cx);
                                })),
                        ),
                )
                .into_any_element(),
        )
    }

    pub(super) fn render_trash_question(
        &self,
        palette: SagePalette,
        window: &mut Window,
        cx: &mut Context<EditorRail>,
    ) -> Option<AnyElement> {
        let (resource, is_dir) = self.confirm_trash.as_ref()?;
        let path = &resource.relative_path;
        let kind = if *is_dir { "folder" } else { "file" };
        let (deleting, cancelling) = (cx.weak_entity(), cx.weak_entity());
        let cancel = move |window: &mut Window, cx: &mut App| {
            let _ = cancelling.update(cx, |rail, cx| {
                rail.explorer.cancel_crud(cx);
                window.focus(&rail.explorer.focus, cx);
            });
        };
        let dialog = Dialog {
            id: "explorer-trash-question",
            icon: Icon::new(IconName::TriangleAlert).text_color(palette.warning),
            title: format!("Are you sure you want to delete \u{201c}{path}\u{201d}?").into(),
            detail: format!("You can restore this {kind} from the {TRASH_NAME}.").into(),
            buttons: Vec::new(),
            focus: self.question_focus.clone(),
            palette,
        }
        .button(
            "explorer-trash-confirm",
            format!("Move to {TRASH_NAME}"),
            ButtonTone::Danger,
            move |window, cx| {
                let _ = deleting.update(cx, |rail, cx| {
                    rail.move_to_trash(cx);
                    window.focus(&rail.explorer.focus, cx);
                });
            },
        )
        .button(
            "explorer-trash-cancel",
            "Cancel",
            ButtonTone::Primary,
            cancel.clone(),
        );
        Some(dialog_over_window(dialog, cancel, window, cx))
    }
}

fn dir_display(res: &ResourceRef) -> &str {
    if res.relative_path.is_empty() {
        "root"
    } else {
        &res.relative_path
    }
}

impl EditorRail {
    pub(super) fn run_file_work<T: Send + 'static>(
        &mut self,
        work: impl FnOnce(&BackendRuntime, &str) -> AppResult<T> + Send + 'static,
        done: impl FnOnce(&mut Self, &str, Result<T, String>, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let project = project_and_runtime(&self.state, cx).filter(|_| !self.explorer.crud_busy);
        let Some((project_id, runtime)) = project else {
            return;
        };
        self.explorer.crud_busy = true;
        self.explorer.crud_task = Some(cx.spawn(async move |rail, cx| {
            let project = project_id.clone();
            let result = cx
                .background_spawn(async move { work(&runtime, &project) })
                .await;
            let _ = rail.update(cx, |rail, cx| {
                rail.explorer.crud_busy = false;
                rail.explorer.crud_task = None;
                let result = result.map_err(|error| error.public_message());
                done(rail, &project_id, result, cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn shows_files_of(&self, project_id: &str) -> bool {
        self.explorer.tree.project_id() == Some(project_id)
    }

    pub(super) fn submit_crud(&mut self, cx: &mut Context<Self>) {
        let explorer = &self.explorer;
        let name = explorer.crud_input.read(cx).value().trim().to_owned();
        let mode = explorer.crud_mode.clone();
        let Some(mode) = mode.filter(|_| !explorer.crud_busy && !name.is_empty()) else {
            return;
        };
        let (is_folder, renamed_from) = match &mode {
            ExplorerCrudMode::NewFile(_) => (false, None),
            ExplorerCrudMode::NewFolder(_) => (true, None),
            ExplorerCrudMode::Rename(from) => (explorer.tree.is_dir(from), Some(from.clone())),
        };
        if let Some(from) = &renamed_from
            && self.refuse_open_text(from, "renaming", cx)
        {
            return;
        }
        let (done, failed) = match &mode {
            ExplorerCrudMode::NewFile(_) => (format!("Created {name}"), "create"),
            ExplorerCrudMode::NewFolder(_) => (format!("Created folder {name}"), "create"),
            ExplorerCrudMode::Rename(_) => (format!("Renamed to {name}"), "rename to"),
        };
        let failed = format!("Could not {failed} {name}");
        self.run_file_work(
            move |runtime, project| match mode {
                ExplorerCrudMode::NewFile(parent) => {
                    runtime.create_workspace_file(project, &parent, &name)
                }
                ExplorerCrudMode::NewFolder(parent) => {
                    runtime.create_workspace_folder(project, &parent, &name)
                }
                ExplorerCrudMode::Rename(from) => {
                    runtime.rename_workspace_entry(project, &from, &name)
                }
            },
            move |rail, project, result, cx| {
                if let (Some(from), Ok(entry)) = (&renamed_from, &result) {
                    rail.entry_moved(project, from, entry, cx);
                }
                if !rail.shows_files_of(project) {
                    return;
                }
                let entry = match result {
                    Ok(entry) => entry,
                    Err(error) => {
                        return toast(&rail.state, format!("{failed}: {error}"), true, cx);
                    }
                };
                rail.explorer.crud_mode = None;
                if let Some(from) = renamed_from.as_ref().filter(|_| is_folder) {
                    rail.explorer.tree.keep_expanded_after_move(from, &entry);
                }
                rail.explorer.reveal(&rail.state, &entry, cx);
                toast(&rail.state, done, false, cx);
                let opened = entry.clone();
                rail.state.update(cx, |state, cx| match renamed_from {
                    _ if is_folder => {}
                    Some(_) => state.open_file_tab(opened, cx),
                    None => state.open_file_to_type_in(opened, cx),
                });
                rail.explorer.selected_resource = Some(entry);
            },
            cx,
        );
    }

    pub(super) fn request_trash(
        &mut self,
        entry: ResourceRef,
        is_dir: bool,
        cx: &mut Context<Self>,
    ) {
        let Some((project_id, runtime)) = project_and_runtime(&self.state, cx) else {
            return;
        };
        if self.explorer.crud_busy || self.refuse_open_text(&entry, "deleting it", cx) {
            return;
        }
        self.explorer.crud_mode = None;
        if !is_dir {
            self.explorer.confirm_trash = Some((entry, is_dir));
            cx.notify();
            return;
        }
        self.explorer.crud_task = Some(cx.spawn(async move |rail, cx| {
            let (folder, project) = (entry.clone(), project_id.clone());
            let checked = cx.background_spawn(async move {
                runtime.check_folder_can_be_trashed(&project, &folder)
            });
            let checked = checked.await;
            let _ = rail.update(cx, |rail, cx| {
                if !rail.shows_files_of(&project_id) {
                    return;
                }
                match checked {
                    Ok(()) => rail.explorer.confirm_trash = Some((entry, is_dir)),
                    Err(error) => rail.say_not_deleted(&entry, &error.public_message(), cx),
                }
                cx.notify();
            });
        }));
    }

    fn say_not_deleted(&self, entry: &ResourceRef, error: &str, cx: &mut Context<Self>) {
        let words = format!("Could not delete {}: {error}", entry.relative_path);
        toast(&self.state, words, true, cx);
    }

    fn move_to_trash(&mut self, cx: &mut Context<Self>) {
        let question = &mut self.explorer.confirm_trash;
        let Some((entry, is_dir)) = question.take_if(|_| !self.explorer.crud_busy) else {
            return;
        };
        if self.refuse_open_text(&entry, "deleting it", cx) {
            return;
        }
        let trashed = entry.clone();
        self.run_file_work(
            move |runtime, project| runtime.trash_workspace_resource(project, &entry, is_dir),
            move |rail, project, result, cx| {
                if !rail.shows_files_of(project) {
                    return;
                }
                if let Err(error) = result {
                    return rail.say_not_deleted(&trashed, &error, cx);
                }
                rail.explorer.selected_resource = None;
                rail.explorer.refresh(&rail.state, cx);
                rail.state.update(cx, |state, cx| {
                    state.close_resource_tabs(project, &trashed, cx);
                });
                let words = format!("Moved {} to the {TRASH_NAME}", trashed.relative_path);
                toast(&rail.state, words, false, cx);
            },
            cx,
        );
    }

    pub(super) fn refuse_open_text(
        &self,
        file: &ResourceRef,
        action: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        let state = self.state.read(cx);
        let project = state.active_project.as_ref();
        let is_unsaved =
            project.is_some_and(|project| state.has_dirty_editor_tab(&project.id, file));
        if is_unsaved {
            let words = format!("Save or close {} before {action}.", file.relative_path);
            toast(&self.state, words, true, cx);
        }
        is_unsaved
    }
}

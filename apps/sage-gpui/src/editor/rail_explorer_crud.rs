//! Explorer CRUD actions (New File, New Folder, Rename, Move to Trash) via `sage-workspace`.

use gpui::{
    AnyElement, App, Context, Entity, Focusable as _, FontWeight, Window, div, prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Input;
use gpui_component::{Disableable as _, Icon, IconName, Sizable as _, h_flex, v_flex};
use sage_domain::resource::ResourceRef;
use sage_workspace::resource_trash::TRASH_NAME;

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
            self.confirm_trash = None;
            self.crud_mode = Some(ExplorerCrudMode::NewFile(parent));
            self.pending_crud_value = Some(String::new());
            self.focus_crud_pending = true;
            cx.notify();
        }
    }

    pub(super) fn start_new_folder(
        &mut self,
        state: &Entity<WorkbenchState>,
        cx: &mut Context<EditorRail>,
    ) {
        if let Some(parent) = self.resolve_create_parent(state, cx) {
            self.confirm_trash = None;
            self.crud_mode = Some(ExplorerCrudMode::NewFolder(parent));
            self.pending_crud_value = Some(String::new());
            self.focus_crud_pending = true;
            cx.notify();
        }
    }

    pub(super) fn start_rename(
        &mut self,
        res: ResourceRef,
        current_name: String,
        cx: &mut Context<EditorRail>,
    ) {
        self.confirm_trash = None;
        self.crud_mode = Some(ExplorerCrudMode::Rename(res));
        self.pending_crud_value = Some(current_name);
        self.focus_crud_pending = true;
        cx.notify();
    }

    pub(super) fn request_trash(
        &mut self,
        state: &Entity<WorkbenchState>,
        res: ResourceRef,
        is_dir: bool,
        cx: &mut Context<EditorRail>,
    ) {
        let Some((project_id, runtime)) = project_and_runtime(state, cx) else {
            return;
        };
        if self.crud_busy || refuse_if_dirty(state, &project_id, &res, "deleting it", cx) {
            return;
        }
        self.crud_mode = None;
        if !is_dir {
            self.confirm_trash = Some((res, is_dir));
            cx.notify();
            return;
        }
        self.crud_task = Some(cx.spawn(async move |rail, cx| {
            let (folder, project) = (res.clone(), project_id.clone());
            let checked = cx
                .background_executor()
                .spawn(async move { runtime.check_folder_can_be_trashed(&project, &folder) })
                .await;
            let _ = rail.update(cx, |rail, cx| {
                if rail.explorer.tree.project_id() != Some(project_id.as_str()) {
                    return;
                }
                if let Err(error) = checked {
                    let (path, error) = (&res.relative_path, error.public_message());
                    toast(
                        &rail.state,
                        format!("Could not delete {path}: {error}"),
                        true,
                        cx,
                    );
                    return;
                }
                rail.explorer.confirm_trash = Some((res, is_dir));
                cx.notify();
            });
        }));
    }

    pub(super) fn cancel_crud(&mut self, cx: &mut Context<EditorRail>) {
        self.crud_mode = None;
        self.confirm_trash = None;
        cx.notify();
    }

    pub(super) fn submit_crud(
        &mut self,
        state: &Entity<WorkbenchState>,
        cx: &mut Context<EditorRail>,
    ) {
        if self.crud_busy {
            return;
        }
        let Some(mode) = self.crud_mode.clone() else {
            return;
        };
        let basename = self.crud_input.read(cx).value().trim().to_owned();
        if basename.is_empty() {
            return;
        }
        let Some((pid, runtime)) = project_and_runtime(state, cx) else {
            return;
        };
        let renamed_from = match &mode {
            ExplorerCrudMode::Rename(src) => Some(src.clone()),
            _ => None,
        };
        if let Some(src) = &renamed_from
            && refuse_if_dirty(state, &pid, src, "renaming", cx)
        {
            return;
        }
        self.crud_busy = true;
        let expected_pid = pid.clone();
        let is_folder = match &mode {
            ExplorerCrudMode::NewFile(_) => false,
            ExplorerCrudMode::NewFolder(_) => true,
            ExplorerCrudMode::Rename(src) => self.tree.is_dir(src),
        };
        self.crud_task = Some(cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    let failed = match mode {
                        ExplorerCrudMode::Rename(_) => format!("Could not rename to {basename}"),
                        _ => format!("Could not create {basename}"),
                    };
                    match mode {
                        ExplorerCrudMode::NewFile(parent) => runtime
                            .create_workspace_file(&pid, &parent, &basename)
                            .map(|res| (res, format!("Created {basename}"))),
                        ExplorerCrudMode::NewFolder(parent) => runtime
                            .create_workspace_folder(&pid, &parent, &basename)
                            .map(|res| (res, format!("Created folder {basename}"))),
                        ExplorerCrudMode::Rename(src) => runtime
                            .rename_workspace_entry(&pid, &src, &basename)
                            .map(|res| (res, format!("Renamed to {basename}"))),
                    }
                    .map_err(|e| format!("{failed}: {}", e.public_message()))
                })
                .await;
            let _ = this.update(cx, |rail, cx| {
                rail.explorer.crud_busy = false;
                rail.explorer.crud_task = None;
                if let (Some(src), Ok((res, _))) = (&renamed_from, &outcome) {
                    rail.entry_moved(&expected_pid, src, res, cx);
                }
                if rail.explorer.tree.project_id() != Some(expected_pid.as_str()) {
                    return;
                }
                match outcome {
                    Ok((res, msg)) => {
                        rail.explorer.crud_mode = None;
                        if let Some(src) = renamed_from.as_ref().filter(|_| is_folder) {
                            rail.explorer.tree.keep_expanded_after_move(src, &res);
                        }
                        rail.explorer.reveal(&rail.state, &res, cx);
                        rail.state.update(cx, |st, cx| {
                            st.push_toast(msg, false);
                            if is_folder {
                                return;
                            }
                            if renamed_from.is_some() {
                                st.open_file_tab(res.clone(), cx);
                            } else {
                                st.open_file_to_type_in(res.clone(), cx);
                            }
                        });
                        rail.explorer.selected_resource = Some(res);
                    }
                    Err(err) => toast(&rail.state, err, true, cx),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn confirm_trash_action(
        &mut self,
        state: &Entity<WorkbenchState>,
        cx: &mut Context<EditorRail>,
    ) {
        if self.crud_busy {
            return;
        }
        let Some((res, is_dir)) = self.confirm_trash.take() else {
            return;
        };
        let Some((pid, runtime)) = project_and_runtime(state, cx) else {
            return;
        };
        if refuse_if_dirty(state, &pid, &res, "deleting it", cx) {
            return;
        }
        self.crud_busy = true;
        let trashed = res.clone();
        let expected_pid = pid.clone();
        let label = res.relative_path.clone();
        self.crud_task = Some(cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    runtime
                        .trash_workspace_resource(&pid, &res, is_dir)
                        .map_err(|e| e.public_message())
                })
                .await;
            let _ = this.update(cx, |rail, cx| {
                rail.explorer.crud_busy = false;
                rail.explorer.crud_task = None;
                if rail.explorer.tree.project_id() != Some(expected_pid.as_str()) {
                    return;
                }
                match outcome {
                    Ok(()) => {
                        rail.explorer.selected_resource = None;
                        rail.explorer.refresh(&rail.state, cx);
                        rail.state.update(cx, |st, cx| {
                            st.close_resource_tabs(&expected_pid, &trashed, cx);
                        });
                        toast(
                            &rail.state,
                            format!("Moved {label} to the {TRASH_NAME}"),
                            false,
                            cx,
                        );
                    }
                    Err(err) => toast(
                        &rail.state,
                        format!("Could not delete {label}: {err}"),
                        true,
                        cx,
                    ),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn render_crud_banner(
        &self,
        p: SagePalette,
        cx: &mut Context<EditorRail>,
    ) -> Option<AnyElement> {
        if let Some(mode) = &self.crud_mode {
            let (title, btn_label) = match mode {
                ExplorerCrudMode::NewFile(parent) => {
                    (format!("New file in {}", dir_display(parent)), "Create")
                }
                ExplorerCrudMode::NewFolder(parent) => {
                    (format!("New folder in {}", dir_display(parent)), "Create")
                }
                ExplorerCrudMode::Rename(src) => {
                    (format!("Rename {}", src.relative_path), "Rename")
                }
            };
            return Some(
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
                                        this.explorer.submit_crud(&this.state, cx);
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
            );
        }
        None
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
                    rail.explorer.confirm_trash_action(&rail.state, cx);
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

/// Refuses an Explorer rename or trash of a file whose open tab holds unsaved edits.
pub(super) fn refuse_if_dirty(
    state: &Entity<WorkbenchState>,
    project_id: &str,
    res: &ResourceRef,
    action: &str,
    cx: &mut Context<EditorRail>,
) -> bool {
    let dirty = state.read(cx).has_dirty_editor_tab(project_id, res);
    if dirty {
        let msg = format!("Save or close {} before {action}.", res.relative_path);
        toast(state, msg, true, cx);
    }
    dirty
}

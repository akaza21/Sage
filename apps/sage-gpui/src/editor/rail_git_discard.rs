//! Stage, unstage and discard files; a discard refuses files with unsaved text.

use std::io::{Error, ErrorKind};

use gpui::{App, Context, Entity};
use sage_core::error::{AppError, AppResult};
use sage_domain::file_operations::GitFileMutationAction;
use sage_domain::resource::ResourceRef;
use sage_workspace::resource_trash::TRASH_NAME;

use crate::state::WorkbenchState;
use crate::ui::toast;

use super::git_rules::is_safe_discard;
use super::rail::{EditorRail, project_and_runtime};
use super::rail_explorer_crud::refuse_if_dirty;
use super::rail_git::{GitRailState, GitWorkMeta};
use super::rail_git_questions::{Question, Resolution};
use super::rail_git_tree::is_root_truncated;

impl GitRailState {
    pub(super) fn change_files(
        &mut self,
        state: &Entity<WorkbenchState>,
        root_id: String,
        resources: Vec<ResourceRef>,
        action: GitFileMutationAction,
        cx: &mut Context<EditorRail>,
    ) {
        if self.busy || resources.is_empty() {
            return;
        }
        self.confirm_discard = None;
        self.question = None;
        let Some((pid, runtime)) = project_and_runtime(state, cx) else {
            return;
        };
        let keeps_text = matches!(
            action,
            GitFileMutationAction::Stage | GitFileMutationAction::Unstage
        );
        if !keeps_text && refuse_unsaved(state, &pid, &resources, cx) {
            return;
        }
        let change = move || runtime.git_change_files(&pid, &root_id, &resources, action);
        self.start_change(change, cx);
    }

    /// Stages or unstages all of `shown`, and also what a cut list does not show.
    pub(super) fn change_all(
        &mut self,
        state: &Entity<WorkbenchState>,
        root_id: String,
        shown: Vec<ResourceRef>,
        action: GitFileMutationAction,
        cx: &mut Context<EditorRail>,
    ) {
        if !is_list_cut(state, &root_id, cx) {
            return self.change_files(state, root_id, shown, action, cx);
        }
        let Some((pid, runtime)) = project_and_runtime(state, cx).filter(|_| !self.busy) else {
            return;
        };
        self.confirm_discard = None;
        self.question = None;
        self.start_change(move || runtime.git_change_all(&pid, &root_id, action), cx);
    }

    fn start_change(
        &mut self,
        change: impl FnOnce() -> AppResult<usize> + Send + 'static,
        cx: &mut Context<EditorRail>,
    ) {
        let meta = GitWorkMeta {
            success_toast: None,
            err_prefix: "Git action failed",
        };
        let change = move || change().map_err(|err| err.public_message());
        self.spawn_git_work_then(meta, change, EditorRail::say_left_out, cx);
    }

    pub(super) fn resolve_conflict(
        &mut self,
        state: &Entity<WorkbenchState>,
        resolution: Resolution,
        confirmed: bool,
        cx: &mut Context<EditorRail>,
    ) {
        self.confirm_discard = None;
        self.question = None;
        let Some((pid, runtime)) = project_and_runtime(state, cx) else {
            return;
        };
        let (file, action) = (resolution.file.clone(), resolution.action);
        if self.busy || refuse_if_dirty(state, &pid, &file, "resolving its conflict", cx) {
            return;
        }
        let meta = GitWorkMeta {
            success_toast: None,
            err_prefix: "Could not resolve the conflict",
        };
        self.spawn_git_work_then(
            meta,
            move || {
                runtime
                    .git_resolve_conflict(&pid, &file, action, confirmed)
                    .map_err(|err| err.public_message())
            },
            move |rail, is_done, cx| {
                if !is_done {
                    let root_id = resolution.file.root_id.clone();
                    rail.git.ask(root_id, Question::Resolve(resolution), cx);
                }
            },
            cx,
        );
    }

    pub(super) fn discard_files(
        &mut self,
        state: &Entity<WorkbenchState>,
        root_id: String,
        changed: Vec<ResourceRef>,
        new: Vec<ResourceRef>,
        cx: &mut Context<EditorRail>,
    ) {
        if self.busy {
            return;
        }
        self.confirm_discard = None;
        let Some((pid, runtime)) = project_and_runtime(state, cx) else {
            return;
        };
        if refuse_unsaved(state, &pid, changed.iter().chain(&new), cx) {
            return;
        }
        let meta = GitWorkMeta {
            success_toast: None,
            err_prefix: "Discard failed",
        };
        let (trashed_in, trashed) = (pid.clone(), new.clone());
        self.spawn_git_work_then(
            meta,
            move || {
                let left_out = if changed.is_empty() {
                    0
                } else {
                    runtime
                        .git_change_files(&pid, &root_id, &changed, GitFileMutationAction::Discard)
                        .map_err(|err| err.public_message())?
                };
                let is_missing = |err: &Error| err.kind() == ErrorKind::NotFound;
                let is_gone = |file: &ResourceRef| {
                    let root = runtime.project_root_path(&pid, &file.root_id);
                    root.is_some_and(|root| {
                        let entry = root.join(&file.relative_path).symlink_metadata();
                        entry.is_err_and(|err| is_missing(&err))
                    })
                };
                let mut moved = Vec::new();
                for file in new {
                    match runtime.trash_workspace_resource(&pid, &file, false) {
                        Ok(()) => moved.push(file.relative_path),
                        Err(AppError::Io(err)) if is_missing(&err) && is_gone(&file) => {}
                        Err(err) => return Err(err.public_message()),
                    }
                }
                Ok((left_out, moved))
            },
            move |rail, (left_out, moved), cx| {
                rail.say_left_out(left_out, cx);
                rail.state.update(cx, |state, cx| {
                    for file in &trashed {
                        state.close_resource_tabs(&trashed_in, file, cx);
                    }
                    let what = match moved.as_slice() {
                        [] => return,
                        [path] => path.clone(),
                        paths => format!("{} files", paths.len()),
                    };
                    state.push_toast(format!("Moved {what} to the {TRASH_NAME}"), false);
                });
            },
            cx,
        );
    }

    pub(super) fn ask_to_discard_all(
        &mut self,
        state: &Entity<WorkbenchState>,
        root_id: String,
        cx: &mut Context<EditorRail>,
    ) {
        if !refuse_cut_list(state, &root_id, cx) {
            self.ask(root_id, Question::DiscardAll, cx);
        }
    }

    pub(super) fn discard_all_safe_in_root(
        &mut self,
        state: &Entity<WorkbenchState>,
        root_id: String,
        cx: &mut Context<EditorRail>,
    ) {
        if refuse_cut_list(state, &root_id, cx) {
            return;
        }
        let safe: Vec<ResourceRef> = state
            .read(cx)
            .repositories
            .roots
            .iter()
            .find(|r| r.root_id == root_id)
            .map(|r| {
                r.changes
                    .iter()
                    .filter(|c| is_safe_discard(c))
                    .map(|c| c.resource.clone())
                    .collect()
            })
            .unwrap_or_default();
        self.change_files(state, root_id, safe, GitFileMutationAction::Discard, cx);
    }
}

pub(super) fn is_list_cut(state: &Entity<WorkbenchState>, root_id: &str, cx: &App) -> bool {
    let mut roots = state.read(cx).repositories.roots.iter();
    roots.any(|root| root.root_id == root_id && is_root_truncated(root))
}

fn refuse_cut_list(
    state: &Entity<WorkbenchState>,
    root_id: &str,
    cx: &mut Context<EditorRail>,
) -> bool {
    let is_cut = is_list_cut(state, root_id, cx);
    if is_cut {
        let words = "There are more changes than Sage can show, so it does not discard them all at once. Discard a file or a folder at a time, or commit first.";
        toast(state, words, true, cx);
    }
    is_cut
}

fn refuse_unsaved<'a>(
    state: &Entity<WorkbenchState>,
    project_id: &str,
    files: impl IntoIterator<Item = &'a ResourceRef>,
    cx: &mut Context<EditorRail>,
) -> bool {
    files
        .into_iter()
        .any(|file| refuse_if_dirty(state, project_id, file, "discarding its changes", cx))
}

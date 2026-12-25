//! Stage, unstage and discard files; a discard refuses files with unsaved text.

use std::io::{Error, ErrorKind};

use gpui::Context;
use sage_core::error::AppError;
use sage_domain::file_operations::GitFileMutationAction;
use sage_domain::resource::ResourceRef;
use sage_workspace::resource_trash::TRASH_NAME;

use crate::ui::toast;

use super::git_rules::is_safe_discard;
use super::rail::EditorRail;
use super::rail_explorer_crud::refuse_if_dirty;
use super::rail_git::{is_list_cut, repository};
use super::rail_git_questions::{Question, Resolution};

const CHANGE_FAILED: &str = "Git action failed";

impl EditorRail {
    pub(super) fn change_files(
        &mut self,
        root_id: String,
        resources: Vec<ResourceRef>,
        action: GitFileMutationAction,
        cx: &mut Context<Self>,
    ) {
        use GitFileMutationAction::{Stage, Unstage};
        if self.git.busy || resources.is_empty() {
            return;
        }
        self.git.close_questions();
        if !matches!(action, Stage | Unstage) && self.refuse_unsaved(&resources, cx) {
            return;
        }
        self.run_git(
            CHANGE_FAILED,
            move |runtime, project_id| {
                let changed = runtime.git_change_files(project_id, &root_id, &resources, action);
                changed.map_err(|err| err.public_message())
            },
            Self::say_left_out,
            cx,
        );
    }

    /// Stages or unstages all of `shown`, and also what a cut list does not show.
    pub(super) fn change_all(
        &mut self,
        root_id: String,
        shown: Vec<ResourceRef>,
        action: GitFileMutationAction,
        cx: &mut Context<Self>,
    ) {
        if !is_list_cut(&self.state, &root_id, cx) {
            return self.change_files(root_id, shown, action, cx);
        }
        let started = self.run_git(
            CHANGE_FAILED,
            move |runtime, project_id| {
                let changed = runtime.git_change_all(project_id, &root_id, action);
                changed.map_err(|err| err.public_message())
            },
            Self::say_left_out,
            cx,
        );
        if started {
            self.git.close_questions();
        }
    }

    pub(super) fn resolve_conflict(
        &mut self,
        resolution: Resolution,
        confirmed: bool,
        cx: &mut Context<Self>,
    ) {
        self.git.close_questions();
        let (file, action) = (resolution.file.clone(), resolution.action);
        if self.git.busy || self.refuse_open_text(&file, "resolving its conflict", cx) {
            return;
        }
        self.run_git(
            "Could not resolve the conflict",
            move |runtime, project_id| {
                runtime
                    .git_resolve_conflict(project_id, &file, action, confirmed)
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
        root_id: String,
        changed: Vec<ResourceRef>,
        new: Vec<ResourceRef>,
        cx: &mut Context<Self>,
    ) {
        if self.git.busy {
            return;
        }
        self.git.confirm_discard = None;
        if self.refuse_unsaved(changed.iter().chain(&new), cx) {
            return;
        }
        let trashed = new.clone();
        self.run_git(
            "Discard failed",
            move |runtime, project_id| {
                let left_out = if changed.is_empty() {
                    0
                } else {
                    runtime
                        .git_change_files(
                            project_id,
                            &root_id,
                            &changed,
                            GitFileMutationAction::Discard,
                        )
                        .map_err(|err| err.public_message())?
                };
                let is_missing = |err: &Error| err.kind() == ErrorKind::NotFound;
                let is_gone = |file: &ResourceRef| {
                    let root = runtime.project_root_path(project_id, &file.root_id);
                    root.is_some_and(|root| {
                        let entry = root.join(&file.relative_path).symlink_metadata();
                        entry.is_err_and(|err| is_missing(&err))
                    })
                };
                let mut moved = Vec::new();
                for file in new {
                    match runtime.trash_workspace_resource(project_id, &file, false) {
                        Ok(()) => moved.push(file.relative_path),
                        Err(AppError::Io(err)) if is_missing(&err) && is_gone(&file) => {}
                        Err(err) => return Err(err.public_message()),
                    }
                }
                Ok((project_id.to_owned(), left_out, moved))
            },
            move |rail, (trashed_in, left_out, moved), cx| {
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

    pub(super) fn ask_to_discard_all(&mut self, root_id: String, cx: &mut Context<Self>) {
        if !self.refuse_cut_list(&root_id, cx) {
            self.git.ask(root_id, Question::DiscardAll, cx);
        }
    }

    pub(super) fn discard_all_safe_in_root(&mut self, root_id: String, cx: &mut Context<Self>) {
        if self.refuse_cut_list(&root_id, cx) {
            return;
        }
        let root = repository(self.state.read(cx), &root_id);
        let changes = root.into_iter().flat_map(|root| &root.changes);
        let safe = changes.filter(|change| is_safe_discard(change));
        let safe = safe.map(|change| change.resource.clone()).collect();
        self.change_files(root_id, safe, GitFileMutationAction::Discard, cx);
    }

    fn refuse_cut_list(&self, root_id: &str, cx: &mut Context<Self>) -> bool {
        let is_cut = is_list_cut(&self.state, root_id, cx);
        if is_cut {
            let words = "There are more changes than Sage can show, so it does not discard them all at once. Discard a file or a folder at a time, or commit first.";
            toast(&self.state, words, true, cx);
        }
        is_cut
    }

    fn refuse_open_text(&self, file: &ResourceRef, action: &str, cx: &mut Context<Self>) -> bool {
        let project = self.state.read(cx).active_project.as_ref();
        project
            .map(|project| project.id.clone())
            .is_some_and(|project_id| refuse_if_dirty(&self.state, &project_id, file, action, cx))
    }

    fn refuse_unsaved<'a>(
        &self,
        files: impl IntoIterator<Item = &'a ResourceRef>,
        cx: &mut Context<Self>,
    ) -> bool {
        let mut files = files.into_iter();
        files.any(|file| self.refuse_open_text(file, "discarding its changes", cx))
    }
}

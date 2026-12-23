//! Reads the stashes of the shown repositories, and saves, restores and drops one.

use std::collections::HashMap;

use gpui::{AppContext as _, Context, Entity, Window};
use sage_git::stash::{Stash, StashApplied};

use crate::runtime::BackendRuntime;
use crate::state::WorkbenchState;
use crate::ui::toast;

use super::rail::{EditorRail, project_and_runtime};
use super::rail_git::{GitRailState, GitWorkMeta};
use super::rail_git_questions::Question;
use super::rail_git_repositories::RepositoryPart;

impl GitRailState {
    pub(super) fn is_part_open(&self, root_id: &str, part: RepositoryPart) -> bool {
        self.open_parts.contains(&(root_id.to_owned(), part))
    }

    pub(super) fn stashes(&self, root_id: &str) -> &[Stash] {
        let list = self.stash_lists.get(root_id);
        list.map_or(&[], |list| &list.stashes)
    }

    pub(super) fn stashes_are_cut(&self, root_id: &str) -> bool {
        let list = self.stash_lists.get(root_id);
        list.is_some_and(|list| list.truncated)
    }

    pub(super) fn load_stashes(
        &mut self,
        state: &Entity<WorkbenchState>,
        cx: &mut Context<EditorRail>,
    ) {
        let Some((project_id, runtime)) = project_and_runtime(state, cx) else {
            return;
        };
        if !self.repositories_open {
            return;
        }
        let roots = &state.read(cx).repositories.roots;
        let roots = roots.iter().filter(|root| root.state == "repository");
        let roots: Vec<String> = roots.map(|root| root.root_id.clone()).collect();
        let read = cx.background_spawn(async move {
            let lists = roots.into_iter().filter_map(|root_id| {
                let list = runtime.git_stashes(&project_id, &root_id).ok()?;
                Some((root_id, list))
            });
            lists.collect::<HashMap<_, _>>()
        });
        self.stash_read = Some(cx.spawn(async move |rail, cx| {
            let lists = read.await;
            let _ = rail.update(cx, |rail, cx| {
                rail.git.stash_lists = lists;
                cx.notify();
            });
        }));
    }

    pub(super) fn ask_to_stash(
        &mut self,
        root_id: String,
        window: &mut Window,
        cx: &mut Context<EditorRail>,
    ) {
        self.question = Some((root_id, Question::Stash));
        self.stash_message.update(cx, |message, cx| {
            message.set_value("", window, cx);
            message.focus(window, cx);
        });
        cx.notify();
    }

    fn stash_work_allowed(
        &self,
        state: &Entity<WorkbenchState>,
        root_id: &str,
        action: &str,
        cx: &mut Context<EditorRail>,
    ) -> Option<(String, BackendRuntime)> {
        let (project_id, runtime) = project_and_runtime(state, cx).filter(|_| !self.busy)?;
        let unsaved = state.read(cx).unsaved_file_in_root(&project_id, root_id);
        if let Some(file) = unsaved {
            let words = format!("Save or close {} {action}.", file.relative_path);
            toast(state, words, true, cx);
            return None;
        }
        Some((project_id, runtime))
    }

    pub(super) fn save_stash(
        &mut self,
        state: &Entity<WorkbenchState>,
        root_id: String,
        cx: &mut Context<EditorRail>,
    ) {
        let allowed = self.stash_work_allowed(state, &root_id, "before stashing", cx);
        let Some((pid, runtime)) = allowed else {
            return;
        };
        self.question = None;
        let message = self.stash_message.read(cx).value().trim().to_owned();
        let meta = GitWorkMeta {
            success_toast: Some("Stashed the changes".into()),
            err_prefix: "Stash failed",
        };
        self.spawn_git_work_then(
            meta,
            move || {
                let message = (!message.is_empty()).then_some(message.as_str());
                runtime
                    .git_save_stash(&pid, &root_id, message)
                    .map_err(|err| err.public_message())
            },
            |rail, (), cx| rail.git.load_stashes(&rail.state, cx),
            cx,
        );
    }

    pub(super) fn restore_stash(
        &mut self,
        state: &Entity<WorkbenchState>,
        root_id: String,
        oid: String,
        keep: bool,
        cx: &mut Context<EditorRail>,
    ) {
        let allowed = self.stash_work_allowed(state, &root_id, "before you bring back a stash", cx);
        let Some((pid, runtime)) = allowed else {
            return;
        };
        let meta = GitWorkMeta {
            success_toast: None,
            err_prefix: if keep { "Apply failed" } else { "Pop failed" },
        };
        self.spawn_git_work_then(
            meta,
            move || {
                runtime
                    .git_restore_stash(&pid, &root_id, &oid, keep)
                    .map_err(|err| err.public_message())
            },
            move |rail, applied, cx| {
                let words = match applied {
                    StashApplied::Complete if keep => "Applied the stash and kept it",
                    StashApplied::Complete => "Popped the stash",
                    StashApplied::NotStaged => {
                        "The files are back, but not which of them were staged. The stash is kept."
                    }
                    StashApplied::StillListed => {
                        "The files are back, but the stash could not be dropped."
                    }
                    StashApplied::Conflicts => {
                        "The stash conflicts with your files. Resolve the conflicts. The stash is kept."
                    }
                };
                toast(
                    &rail.state,
                    words,
                    applied != StashApplied::Complete,
                    cx,
                );
                rail.git.pause_second_clicks(cx);
                rail.git.load_stashes(&rail.state, cx);
            },
            cx,
        );
    }

    pub(super) fn drop_stash(
        &mut self,
        state: &Entity<WorkbenchState>,
        root_id: String,
        oid: String,
        cx: &mut Context<EditorRail>,
    ) {
        let Some((pid, runtime)) = project_and_runtime(state, cx).filter(|_| !self.busy) else {
            return;
        };
        self.question = None;
        let meta = GitWorkMeta {
            success_toast: Some("Dropped the stash".into()),
            err_prefix: "Drop failed",
        };
        self.spawn_git_work_then(
            meta,
            move || {
                runtime
                    .git_drop_stash(&pid, &root_id, &oid)
                    .map_err(|err| err.public_message())
            },
            |rail, (), cx| rail.git.load_stashes(&rail.state, cx),
            cx,
        );
    }
}

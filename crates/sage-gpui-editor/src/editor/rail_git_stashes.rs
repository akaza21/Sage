//! Reads the stashes of the shown repositories, and saves, restores and drops one.

use std::collections::HashMap;

use gpui::{AppContext as _, Context, Task, Window};
use sage_git::stash::{Stash, StashApplied};

use sage_gpui_core::runtime::BackendRuntime;
use sage_gpui_core::ui::toast;

use super::rail::{EditorRail, project_and_runtime};
use super::rail_git::GitRailState;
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

    pub(super) fn ask_to_stash(
        &mut self,
        root_id: String,
        window: &mut Window,
        cx: &mut Context<EditorRail>,
    ) {
        self.repositories_open = true;
        self.stash_message.update(cx, |message, cx| {
            message.set_value("", window, cx);
        });
        self.ask(root_id, Question::Stash, cx);
    }
}

impl EditorRail {
    pub(super) fn load_stashes(&mut self, cx: &mut Context<Self>) {
        self.git.stash_read = self.read_repositories(
            |runtime, project_id, root_id| runtime.git_stashes(project_id, root_id).ok(),
            |git, lists| git.stash_lists = lists,
            cx,
        );
    }

    pub(super) fn read_repositories<T: Send + 'static>(
        &self,
        read: impl Fn(&BackendRuntime, &str, &str) -> Option<T> + Send + 'static,
        show: impl FnOnce(&mut GitRailState, HashMap<String, T>) + 'static,
        cx: &mut Context<Self>,
    ) -> Option<Task<()>> {
        let (project_id, runtime) = project_and_runtime(&self.state, cx)?;
        let roots = self.state.read(cx).repositories.roots.iter();
        let roots = roots.filter(|root| root.state == "repository");
        let roots: Vec<String> = roots.map(|root| root.root_id.clone()).collect();
        let lists = cx.background_spawn(async move {
            let lists = roots.into_iter().filter_map(|root_id| {
                let list = read(&runtime, &project_id, &root_id)?;
                Some((root_id, list))
            });
            lists.collect()
        });
        Some(cx.spawn(async move |rail, cx| {
            let lists = lists.await;
            let _ = rail.update(cx, |rail, cx| {
                show(&mut rail.git, lists);
                cx.notify();
            });
        }))
    }

    fn unsaved_text_blocks(&self, root_id: &str, action: &str, cx: &mut Context<Self>) -> bool {
        let state = self.state.read(cx);
        let project = state.active_project.as_ref();
        let unsaved = project.and_then(|project| state.unsaved_file_in_root(&project.id, root_id));
        if let Some(file) = &unsaved {
            let words = format!("Save or close {} {action}.", file.relative_path);
            toast(&self.state, words, true, cx);
        }
        unsaved.is_some()
    }

    pub(super) fn save_stash(&mut self, root_id: String, cx: &mut Context<Self>) {
        if self.git.busy || self.unsaved_text_blocks(&root_id, "before stashing", cx) {
            return;
        }
        let message = self.git.stash_message.read(cx).value().trim().to_owned();
        self.answer_with_git(
            "Could not stash",
            move |runtime, project_id| {
                let message = (!message.is_empty()).then_some(message.as_str());
                let saved = runtime.git_save_stash(project_id, &root_id, message);
                saved.map_err(|err| err.public_message())
            },
            |rail, (), cx| {
                rail.load_stashes(cx);
                rail.say("Stashed the changes", cx);
            },
            cx,
        );
    }

    pub(super) fn restore_stash(
        &mut self,
        root_id: String,
        oid: String,
        keep: bool,
        cx: &mut Context<Self>,
    ) {
        if self.git.busy || self.unsaved_text_blocks(&root_id, "before you bring back a stash", cx)
        {
            return;
        }
        self.run_git(
            if keep { "Could not apply the stash" } else { "Could not pop the stash" },
            move |runtime, project_id| {
                let restored = runtime.git_restore_stash(project_id, &root_id, &oid, keep);
                restored.map_err(|err| err.public_message())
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
                rail.load_stashes(cx);
            },
            cx,
        );
    }

    pub(super) fn drop_stash(&mut self, root_id: String, oid: String, cx: &mut Context<Self>) {
        self.answer_with_git(
            "Drop failed",
            move |runtime, project_id| {
                let dropped = runtime.git_drop_stash(project_id, &root_id, &oid);
                dropped.map_err(|err| err.public_message())
            },
            |rail, (), cx| {
                rail.load_stashes(cx);
                rail.say("Dropped the stash", cx);
            },
            cx,
        );
    }
}

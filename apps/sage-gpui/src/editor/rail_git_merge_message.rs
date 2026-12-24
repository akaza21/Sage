//! The message Git prepares for a merge. It is read again at each change of the repository and by
//! Commit, because the merge may be another one by then.

use gpui::{AppContext as _, Context, Entity, Window};

use crate::state::WorkbenchState;
use crate::ui::toast;

use super::git_rules::Transport;
use super::rail::{EditorRail, project_and_runtime};
use super::rail_git::{GitRailState, GitWorkMeta};

const WRITE_A_MESSAGE: &str = "Write a commit message first.";

impl EditorRail {
    pub(super) fn follow_merges(&mut self, cx: &mut Context<Self>) {
        let Some((project_id, runtime)) = project_and_runtime(&self.state, cx) else {
            return;
        };
        let roots = &self.state.read(cx).repositories.roots;
        let roots = roots
            .iter()
            .map(|root| (root.root_id.clone(), root.merge_in_progress));
        for (root_id, is_merging) in roots.collect::<Vec<_>>() {
            if !is_merging {
                self.git.merge_message_reads.remove(&root_id);
                self.offer_merge_message(&root_id, String::new(), cx);
                continue;
            }
            let (runtime, project_id, root) =
                (runtime.clone(), project_id.clone(), root_id.clone());
            let read =
                cx.background_spawn(async move { runtime.git_merge_message(&project_id, &root) });
            let root = root_id.clone();
            let offer = cx.spawn(async move |rail, cx| {
                let Ok(message) = read.await else { return };
                let _ = rail.update(cx, |rail, cx| {
                    rail.offer_merge_message(&root, message, cx);
                });
            });
            self.git.merge_message_reads.insert(root_id, offer);
        }
    }

    fn offer_merge_message(&mut self, root_id: &str, message: String, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let (offered, shown) = (state.merge_message(root_id), state.commit_message(root_id));
        if message == offered {
            return;
        }
        if shown.is_empty() || shown == offered {
            self.set_commit_message(root_id, message.clone(), cx);
        }
        self.state
            .update(cx, |state, _| state.set_merge_message(root_id, message));
        cx.notify();
    }
}

impl GitRailState {
    pub(super) fn start_commit(
        &mut self,
        state: &Entity<WorkbenchState>,
        root_id: &str,
        then: Option<Transport>,
        window: &mut Window,
        cx: &mut Context<EditorRail>,
    ) {
        let shown = self.message(root_id, cx);
        if self.shows_merge_message(state, root_id, &shown, cx) {
            self.commit_merge_with_its_message(state, root_id.to_owned(), shown, then, cx);
        } else if !shown.is_empty() {
            self.commit_root(state, root_id.to_owned(), shown, then, false, cx);
        } else if let Some(commit_box) = self.commit_boxes.get(root_id) {
            commit_box
                .message
                .update(cx, |message, cx| message.focus(window, cx));
            toast(state, WRITE_A_MESSAGE, true, cx);
        }
    }

    fn shows_merge_message(
        &self,
        state: &Entity<WorkbenchState>,
        root_id: &str,
        shown: &str,
        cx: &Context<EditorRail>,
    ) -> bool {
        let state = state.read(cx);
        let mut roots = state.repositories.roots.iter();
        roots.any(|root| root.root_id == root_id && root.merge_in_progress)
            && state.merge_message(root_id) == shown
    }

    fn commit_merge_with_its_message(
        &mut self,
        state: &Entity<WorkbenchState>,
        root_id: String,
        shown: String,
        then: Option<Transport>,
        cx: &mut Context<EditorRail>,
    ) {
        let Some((project_id, runtime)) = project_and_runtime(state, cx).filter(|_| !self.busy)
        else {
            return;
        };
        let read_root = root_id.clone();
        let meta = GitWorkMeta {
            success_toast: None,
            err_prefix: "Commit failed",
        };
        self.spawn_git_work_then(
            meta,
            move || {
                let message = runtime.git_merge_message(&project_id, &read_root);
                Ok(message.unwrap_or_default())
            },
            move |rail, message, cx| {
                if rail.git.message(&root_id, cx) != shown {
                    return;
                }
                let message = if message.is_empty() { shown } else { message };
                if message.is_empty() {
                    toast(&rail.state, WRITE_A_MESSAGE, true, cx);
                    return;
                }
                rail.offer_merge_message(&root_id, message.clone(), cx);
                rail.git
                    .commit_root(&rail.state, root_id, message, then, false, cx);
            },
            cx,
        );
    }
}

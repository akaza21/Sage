//! The message Git prepares for a merge. It is read again at each change of the repository and by
//! Commit, because the merge may be another one by then.

use gpui::{AppContext as _, Context, Window};

use crate::ui::toast;

use super::git_rules::Transport;
use super::rail::{EditorRail, project_and_runtime};
use super::rail_git::repository;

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

    pub(super) fn start_commit(
        &mut self,
        root_id: &str,
        then: Option<Transport>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let shown = self.git.message(root_id, cx);
        let state = self.state.read(cx);
        let is_merging = repository(state, root_id).is_some_and(|root| root.merge_in_progress);
        if is_merging && state.merge_message(root_id) == shown {
            self.commit_merge_with_its_message(root_id.to_owned(), shown, then, cx);
        } else if !shown.is_empty() {
            self.commit_root(root_id.to_owned(), shown, then, false, cx);
        } else if let Some(commit_box) = self.git.commit_boxes.get(root_id) {
            commit_box
                .message
                .update(cx, |message, cx| message.focus(window, cx));
            toast(&self.state, WRITE_A_MESSAGE, true, cx);
        }
    }

    fn commit_merge_with_its_message(
        &mut self,
        root_id: String,
        shown: String,
        then: Option<Transport>,
        cx: &mut Context<Self>,
    ) {
        let read_root = root_id.clone();
        self.run_git(
            "Commit failed",
            move |runtime, project_id| {
                let message = runtime.git_merge_message(project_id, &read_root);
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
                rail.commit_root(root_id, message, then, false, cx);
            },
            cx,
        );
    }
}

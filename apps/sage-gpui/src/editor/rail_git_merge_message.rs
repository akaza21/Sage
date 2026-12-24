//! The message Git prepares for a merge, and a commit that starts before it is in the box.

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
            let offered = self.git.merge_messages.get(&root_id).cloned();
            if !is_merging {
                self.git.merge_messages.remove(&root_id);
                let typed = self.state.read(cx).commit_message(&root_id);
                if !typed.is_empty() && offered == Some(typed) {
                    self.set_commit_message(&root_id, String::new(), cx);
                }
            }
            if !is_merging || offered.is_some_and(|message| !message.is_empty()) {
                continue;
            }
            self.git
                .merge_messages
                .insert(root_id.clone(), String::new());
            let (runtime, project_id, root) =
                (runtime.clone(), project_id.clone(), root_id.clone());
            let read =
                cx.background_spawn(async move { runtime.git_merge_message(&project_id, &root) });
            cx.spawn(async move |rail, cx| {
                let Ok(message) = read.await else { return };
                let _ = rail.update(cx, |rail, cx| {
                    if rail.git.merge_messages.contains_key(&root_id) {
                        rail.offer_merge_message(root_id, message, cx);
                    }
                });
            })
            .detach();
        }
    }

    fn offer_merge_message(&mut self, root_id: String, message: String, cx: &mut Context<Self>) {
        if self.state.read(cx).commit_message(&root_id).is_empty() {
            self.set_commit_message(&root_id, message.clone(), cx);
        }
        self.git.merge_messages.insert(root_id, message);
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
        let typed = self.message(root_id, cx);
        if !typed.is_empty() {
            self.commit_root(state, root_id.to_owned(), typed, then, false, cx);
        } else if self.waits_for_merge_message(state, root_id, cx) {
            self.commit_merge_with_its_message(state, root_id.to_owned(), then, cx);
        } else if let Some(commit_box) = self.commit_boxes.get(root_id) {
            commit_box
                .message
                .update(cx, |message, cx| message.focus(window, cx));
            toast(state, WRITE_A_MESSAGE, true, cx);
        }
    }

    fn waits_for_merge_message(
        &self,
        state: &Entity<WorkbenchState>,
        root_id: &str,
        cx: &Context<EditorRail>,
    ) -> bool {
        let roots = &state.read(cx).repositories.roots;
        let is_merging = roots
            .iter()
            .any(|root| root.root_id == root_id && root.merge_in_progress);
        is_merging
            && self
                .merge_messages
                .get(root_id)
                .is_none_or(String::is_empty)
    }

    fn commit_merge_with_its_message(
        &mut self,
        state: &Entity<WorkbenchState>,
        root_id: String,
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
                message.map_err(|err| err.public_message())
            },
            move |rail, message, cx| {
                if !rail.git.message(&root_id, cx).is_empty() {
                    return;
                }
                if message.is_empty() {
                    toast(&rail.state, WRITE_A_MESSAGE, true, cx);
                    return;
                }
                rail.offer_merge_message(root_id.clone(), message.clone(), cx);
                rail.git
                    .commit_root(&rail.state, root_id, message, then, false, cx);
            },
            cx,
        );
    }
}

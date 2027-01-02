//! The message Git prepares for a merge. It is read again at each change of the repository and by
//! Commit, because the merge may be another one by then.

use gpui::{AppContext as _, Context, Window};
use sage_domain::file_operations::GitFileMutationAction;
use sage_git::commit::CONFLICTS_LEFT;
use sage_git::public_error;

use sage_gpui_core::ui::toast;

use super::git_rules::{
    Transport, can_complete_merge, has_conflicts, has_staged_changes, is_unstaged, push_remote,
    unfinished_sequence,
};
use super::rail::{EditorRail, project_and_runtime};
use super::rail_git::repository;
use super::rail_git_questions::Question;
use super::rail_git_tree::is_root_truncated;

const STILL_WORKING: &str = "Git is still working. Try again when it is done.";
const NOT_SENT: &str = "The commit was not pushed, because you opened another project.";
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
            "Could not commit",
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

    pub(super) fn commit_root(
        &mut self,
        root_id: String,
        message: String,
        then: Option<Transport>,
        stage_all_first: bool,
        cx: &mut Context<Self>,
    ) {
        if message.is_empty() || self.git.committing {
            return;
        }
        if self.git.busy {
            return toast(&self.state, STILL_WORKING, true, cx);
        }
        let state = self.state.read(cx);
        let Some(root) = repository(state, &root_id) else {
            return;
        };
        if has_conflicts(root) {
            return toast(&self.state, CONFLICTS_LEFT, true, cx);
        }
        if let Some(sequence) = unfinished_sequence(root) {
            let words = format!(
                "The {} is not finished. Continue or abort it first.",
                sequence.label()
            );
            return toast(&self.state, words, true, cx);
        }
        let stageable = root.changes.iter().filter(|change| is_unstaged(change));
        let stageable: Vec<_> = stageable.map(|change| change.resource.clone()).collect();
        let nothing_picked = !has_staged_changes(root) && !can_complete_merge(root);
        let is_smart = state.is_editor_option_on("git.enableSmartCommit");
        let stage_all_first =
            stage_all_first || (nothing_picked && is_smart && !stageable.is_empty());
        if nothing_picked && !stage_all_first {
            if !stageable.is_empty() {
                self.git.ask(root_id, Question::StageAll(then), cx);
            } else {
                toast(&self.state, "There are no changes to commit.", true, cx);
            }
            return;
        }
        let is_cut = is_root_truncated(root);
        let next = then.zip(push_remote(root));
        let project = state.active_project.as_ref().map(|it| it.id.clone());
        let (done_root, committed_message) = (root_id.clone(), message.clone());
        let started = self.run_git(
            "Could not commit",
            move |runtime, project_id| {
                let left_out = if !stage_all_first || stageable.is_empty() {
                    Ok(0)
                } else if is_cut {
                    runtime.git_stage_all_to_commit(project_id, &root_id)
                } else {
                    let action = GitFileMutationAction::Stage;
                    runtime.git_change_files(project_id, &root_id, &stageable, action)
                };
                let left_out = left_out.map_err(|err| err.public_message())?;
                runtime
                    .git_commit(project_id, &root_id, &message)
                    .map(|_| left_out)
                    .map_err(|err| public_error::commit(&err))
            },
            move |rail, left_out, cx| {
                rail.say_left_out(left_out, cx);
                rail.clear_used_message(&done_root, &committed_message, cx);
                let open = rail.state.read(cx).active_project.as_ref();
                let is_open = open.map(|it| &it.id) == project.as_ref();
                match next {
                    Some((transport, remote)) if is_open => {
                        rail.remote_transport(done_root, remote, transport, cx);
                    }
                    Some(_) => toast(&rail.state, NOT_SENT, true, cx),
                    None => {}
                }
                let what = if stage_all_first { "all" } else { "staged" };
                rail.say(format!("Committed {what} changes"), cx);
            },
            cx,
        );
        if started {
            self.git.close_questions();
            self.git.committing = true;
        }
    }

    pub(super) fn clear_used_message(&mut self, root_id: &str, used: &str, cx: &mut Context<Self>) {
        if self.state.read(cx).commit_message(root_id).trim() == used {
            self.set_commit_message(root_id, String::new(), cx);
        }
    }
}

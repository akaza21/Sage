//! Switches, creates and deletes a branch of a repository.

use gpui::{Context, Window};
use sage_git::public_error;

use sage_gpui_core::state::EditorRailTab;
use sage_gpui_core::ui::toast;

use super::rail::EditorRail;
use super::rail_git::repository;
use super::rail_git_questions::Question;

#[derive(Clone)]
pub enum BranchAction {
    Switch(String),
    CreateWorktree,
    Create { name: String, from: Option<String> },
    Delete(String),
}

impl EditorRail {
    pub(super) fn run_branch_action(
        &mut self,
        root_id: String,
        action: BranchAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.git.busy && !matches!(action, BranchAction::CreateWorktree) {
            let words = "Git is still working. Pick the branch again when it is done.";
            return toast(&self.state, words, true, cx);
        }
        match action {
            BranchAction::Switch(branch) => self.switch_branch(root_id, branch, cx),
            BranchAction::CreateWorktree => {
                let is_remote = self.state.read(cx).active_host_id().is_remote();
                self.git
                    .ask_to_create_worktree(root_id, "", is_remote, window, cx);
                self.show_question(cx);
            }
            BranchAction::Create { name, from } => self.create_branch(root_id, name, from, cx),
            BranchAction::Delete(name) => self.delete_branch(root_id, name, cx),
        }
    }

    pub(super) fn switch_branch(
        &mut self,
        root_id: String,
        branch: String,
        cx: &mut Context<Self>,
    ) {
        let worktrees = self.git.worktrees(&root_id).iter();
        let mut elsewhere = worktrees.filter(|shown| !shown.worktree.is_open_here);
        let used = elsewhere.find(|shown| shown.worktree.branch.as_ref() == Some(&branch));
        let root = repository(self.state.read(cx), &root_id);
        if root.is_some_and(|root| root.branch.as_ref() == Some(&branch)) {
            return;
        }
        let question = if let Some(shown) = used {
            Question::OpenWorktree(shown.clone())
        } else if root.is_some_and(|root| !root.changes.is_empty() || root.changes_overflowed) {
            Question::Switch(branch)
        } else {
            return self.checkout_branch(root_id, branch, cx);
        };
        self.git.ask(root_id, question, cx);
        self.show_question(cx);
    }

    fn show_question(&mut self, cx: &mut Context<Self>) {
        self.git.repositories_open = true;
        self.state.update(cx, |state, cx| {
            state.show_editor_side_bar(EditorRailTab::Git, cx);
        });
    }

    pub(super) fn checkout_branch(
        &mut self,
        root_id: String,
        branch: String,
        cx: &mut Context<Self>,
    ) {
        let done = format!("Switched to branch {branch}");
        self.answer_with_git(
            "Could not switch the branch",
            move |runtime, project_id| {
                let switched = runtime.git_checkout_branch(project_id, &root_id, &branch);
                switched.map_err(|err| public_error::checkout(&err))
            },
            |rail, (), cx| rail.say(done, cx),
            cx,
        );
    }

    fn create_branch(
        &mut self,
        root_id: String,
        name: String,
        from: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let done = format!("Created & switched to {name}");
        self.run_git(
            "Could not create the branch",
            move |runtime, project_id| {
                runtime
                    .git_create_branch(project_id, &root_id, &name, from.as_deref())
                    .map_err(|err| public_error::create_branch(&err))
            },
            |rail, (), cx| rail.say(done, cx),
            cx,
        );
    }

    fn delete_branch(&mut self, root_id: String, name: String, cx: &mut Context<Self>) {
        let done = format!("Deleted branch {name}");
        self.run_git(
            "Could not delete the branch",
            move |runtime, project_id| {
                let deleted = runtime.git_delete_merged_branch(project_id, &root_id, &name);
                deleted.map_err(|err| err.public_message())
            },
            |rail, (), cx| rail.say(done, cx),
            cx,
        );
    }
}

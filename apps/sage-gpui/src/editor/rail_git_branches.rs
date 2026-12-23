//! Switches, creates and deletes a branch of a repository.

use gpui::{Context, Entity, Window};

use crate::state::{EditorRailTab, WorkbenchState};

use super::rail::{EditorRail, project_and_runtime};
use super::rail_git::{GitRailState, GitWorkMeta};
use super::rail_git_questions::Question;

#[derive(Clone)]
pub(crate) enum BranchAction {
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
        let (git, state) = (&mut self.git, &self.state);
        match action {
            BranchAction::Switch(branch) => self.switch_branch(root_id, branch, cx),
            BranchAction::CreateWorktree => {
                git.ask_to_create_worktree(root_id, "", window, cx);
                self.show_question(cx);
            }
            BranchAction::Create { name, from } => {
                git.create_branch(state, root_id, name, from, cx)
            }
            BranchAction::Delete(name) => git.delete_branch(state, root_id, name, cx),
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
        let roots = &self.state.read(cx).repositories.roots;
        let root = roots.iter().find(|root| root.root_id == root_id);
        if root.is_some_and(|root| root.branch.as_ref() == Some(&branch)) {
            return;
        }
        let question = if let Some(shown) = used {
            Question::OpenWorktree(shown.clone())
        } else if root.is_some_and(|root| !root.changes.is_empty() || root.changes_overflowed) {
            Question::Switch(branch)
        } else {
            return self.git.checkout_branch(&self.state, root_id, branch, cx);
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
}
impl GitRailState {
    pub(super) fn checkout_branch(
        &mut self,
        state: &Entity<WorkbenchState>,
        root_id: String,
        branch: String,
        cx: &mut Context<EditorRail>,
    ) {
        if self.busy {
            return;
        }
        let Some((pid, runtime)) = project_and_runtime(state, cx) else {
            return;
        };
        self.question = None;
        let meta = GitWorkMeta {
            success_toast: Some(format!("Switched to branch {branch}")),
            err_prefix: "Checkout failed",
        };
        self.spawn_git_work(
            meta,
            move || {
                runtime
                    .git_checkout_branch(&pid, &root_id, &branch)
                    .map_err(|err| sage_git::public_error::checkout(&err))
            },
            cx,
        );
    }

    fn create_branch(
        &mut self,
        state: &Entity<WorkbenchState>,
        root_id: String,
        name: String,
        from: Option<String>,
        cx: &mut Context<EditorRail>,
    ) {
        let Some((pid, runtime)) = project_and_runtime(state, cx).filter(|_| !self.busy) else {
            return;
        };
        let meta = GitWorkMeta {
            success_toast: Some(format!("Created & switched to {name}")),
            err_prefix: "Create branch failed",
        };
        self.spawn_git_work(
            meta,
            move || {
                runtime
                    .git_create_branch(&pid, &root_id, &name, from.as_deref())
                    .map_err(|err| sage_git::public_error::create_branch(&err))
            },
            cx,
        );
    }

    fn delete_branch(
        &mut self,
        state: &Entity<WorkbenchState>,
        root_id: String,
        name: String,
        cx: &mut Context<EditorRail>,
    ) {
        let Some((pid, runtime)) = project_and_runtime(state, cx).filter(|_| !self.busy) else {
            return;
        };
        let meta = GitWorkMeta {
            success_toast: Some(format!("Deleted branch {name}")),
            err_prefix: "Delete branch failed",
        };
        self.spawn_git_work(
            meta,
            move || {
                runtime
                    .git_delete_merged_branch(&pid, &root_id, &name)
                    .map_err(|err| err.public_message())
            },
            cx,
        );
    }
}

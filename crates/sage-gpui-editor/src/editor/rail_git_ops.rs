//! Menus and folds of the Git side bar, and its remote, sequence and last-commit actions.

use gpui::{Context, Window};
use sage_git::public_error;

use sage_gpui_core::popover::PopoverDismissRegistry;
use sage_gpui_core::runtime::BackendRuntime;

use super::git_rules::{ExclusiveSequence, Transport, push_remote};
use super::rail::EditorRail;
use super::rail_git::{GitRailState, repository};
use super::rail_git_commit::COMMIT_MENU;
use super::rail_git_menus::MORE_MENU;
use super::rail_git_questions::Question;
use super::rail_git_tree::ScmViewMode;

impl GitRailState {
    pub(super) fn toggle_group(
        &mut self,
        root_id: String,
        group: &'static str,
        cx: &mut Context<EditorRail>,
    ) {
        let key = (root_id, group);
        if !self.collapsed_groups.remove(&key) {
            self.collapsed_groups.insert(key);
        }
        cx.notify();
    }

    pub(super) fn toggle_view_mode(&mut self, current: ScmViewMode, cx: &mut Context<EditorRail>) {
        self.view_mode_override = Some(if current == ScmViewMode::Tree {
            ScmViewMode::Flat
        } else {
            ScmViewMode::Tree
        });
        cx.notify();
    }

    pub(super) fn toggle_filter(&mut self, window: &mut Window, cx: &mut Context<EditorRail>) {
        self.filter_open = !self.filter_open;
        self.filter_input.update(cx, |input, cx| {
            if self.filter_open {
                input.focus(window, cx);
            } else {
                input.set_value("", window, cx);
            }
        });
        cx.notify();
    }

    pub(super) fn toggle_folder(
        &mut self,
        root_id: String,
        group: &'static str,
        dir: String,
        currently_collapsed: bool,
        cx: &mut Context<EditorRail>,
    ) {
        self.folder_collapse_overrides
            .insert((root_id, group, dir), !currently_collapsed);
        cx.notify();
    }

    pub(super) fn toggle_more_menu(
        &mut self,
        root_id: String,
        window: &Window,
        cx: &mut Context<EditorRail>,
    ) {
        let shown = self.more_menu_root.as_ref();
        let open = shown.or(self.recent_commits_root.as_ref()) == Some(&root_id);
        let opens = PopoverDismissRegistry::should_open_on_toggle(MORE_MENU, open, window, cx);
        self.more_menu_root = opens.then_some(root_id);
        self.commit_menu_root = None;
        self.recent_commits_root = None;
        cx.notify();
    }

    pub(super) fn toggle_commit_menu(
        &mut self,
        root_id: String,
        window: &Window,
        cx: &mut Context<EditorRail>,
    ) {
        let open = self.commit_menu_root.as_ref() == Some(&root_id);
        let opens = PopoverDismissRegistry::should_open_on_toggle(COMMIT_MENU, open, window, cx);
        self.commit_menu_root = opens.then_some(root_id);
        cx.notify();
    }
}

impl EditorRail {
    pub(super) fn pull_root(&mut self, root_id: String, cx: &mut Context<Self>) {
        let started = self.run_git(
            "Could not pull",
            move |runtime, project_id| {
                let pulled = runtime.git_pull(project_id, &root_id);
                pulled.map_err(|err| public_error::pull(&err))
            },
            |rail, (), cx| rail.say("Pulled latest changes", cx),
            cx,
        );
        if started {
            self.git.more_menu_root = None;
        }
    }

    pub(super) fn remote_transport(
        &mut self,
        root_id: String,
        remote: String,
        transport: Transport,
        cx: &mut Context<Self>,
    ) {
        let state = self.state.read(cx);
        if transport == Transport::Sync && state.is_editor_option_on("git.confirmSync") {
            self.git.more_menu_root = None;
            return self.git.ask(root_id, Question::Sync { remote }, cx);
        }
        self.run_transport(root_id, remote, transport, cx);
    }

    pub(super) fn run_transport(
        &mut self,
        root_id: String,
        remote: String,
        transport: Transport,
        cx: &mut Context<Self>,
    ) {
        let (done, failed) = match transport {
            Transport::Fetch => ("Fetched", "Could not fetch"),
            Transport::Push => ("Pushed to", "Could not push"),
            Transport::Sync => ("Synced with", "Could not sync"),
        };
        let done = format!("{done} {remote}");
        let started = self.run_git(
            failed,
            move |runtime, project_id| {
                match transport {
                    Transport::Fetch => runtime.git_fetch_remote(project_id, &root_id, &remote),
                    Transport::Push => runtime.git_push_remote(project_id, &root_id, &remote),
                    Transport::Sync => runtime.git_sync_remote(project_id, &root_id, &remote),
                }
                .map_err(|err| public_error::remote_transport(&err))
            },
            |rail, (), cx| rail.say(done, cx),
            cx,
        );
        if started {
            self.git.more_menu_root = None;
            self.git.question = None;
        }
    }

    pub(super) fn sync_or_publish(&mut self, root_id: &str, cx: &mut Context<Self>) {
        let Some(root) = repository(self.state.read(cx), root_id) else {
            return;
        };
        let transport = if root.upstream.is_some() {
            Transport::Sync
        } else {
            Transport::Push
        };
        if let Some(remote) = push_remote(root) {
            self.remote_transport(root_id.to_owned(), remote, transport, cx);
        }
    }

    pub(super) fn continue_sequence(
        &mut self,
        root_id: String,
        seq: ExclusiveSequence,
        cx: &mut Context<Self>,
    ) {
        self.run_git(
            "Continue stopped",
            move |runtime, project_id| match seq {
                ExclusiveSequence::Rebase => runtime
                    .git_continue_rebase(project_id, &root_id)
                    .map_err(|err| public_error::rebase(&err)),
                ExclusiveSequence::CherryPick => runtime
                    .git_continue_cherry_pick(project_id, &root_id)
                    .map_err(|err| public_error::cherry_pick(&err)),
                ExclusiveSequence::Revert => runtime
                    .git_continue_revert(project_id, &root_id)
                    .map_err(|err| public_error::revert(&err)),
                ExclusiveSequence::Merge => Err("Use Commit Merge to complete a merge.".into()),
            },
            move |rail, (), cx| rail.say(format!("Continued {}", seq.label()), cx),
            cx,
        );
    }

    pub(super) fn abort_sequence(
        &mut self,
        root_id: String,
        seq: ExclusiveSequence,
        cx: &mut Context<Self>,
    ) {
        self.answer_with_git(
            "Abort failed",
            move |runtime, project_id| {
                let aborted = runtime.git_abort_sequence(project_id, &root_id);
                aborted.map_err(|err| public_error::sequence_abort(&err))
            },
            move |rail, (), cx| rail.say(format!("Aborted {}", seq.label()), cx),
            cx,
        );
    }

    pub(super) fn answer_with_git<T: Send + 'static>(
        &mut self,
        failed: &'static str,
        work: impl FnOnce(&BackendRuntime, &str) -> Result<T, String> + Send + 'static,
        done: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.run_git(failed, work, done, cx) {
            self.git.question = None;
        }
    }

    pub(super) fn amend(&mut self, root_id: String, sha: String, cx: &mut Context<Self>) {
        let message = self.git.message(&root_id, cx);
        let (done_root, used) = (root_id.clone(), message.clone());
        self.answer_with_git(
            "Amend failed",
            move |runtime, project_id| {
                let message = (!message.is_empty()).then_some(message.as_str());
                let amended = runtime.git_amend(project_id, &root_id, &sha, message);
                amended.map_err(|err| public_error::commit(&err))
            },
            move |rail, (), cx| {
                rail.clear_used_message(&done_root, &used, cx);
                rail.say("Amended the last commit", cx);
            },
            cx,
        );
    }

    pub(super) fn undo_last_commit(
        &mut self,
        root_id: String,
        sha: String,
        cx: &mut Context<Self>,
    ) {
        let done_root = root_id.clone();
        let started = self.run_git(
            "Could not undo the commit",
            move |runtime, project_id| {
                let undone = runtime.git_undo_last_commit(project_id, &root_id, &sha);
                undone.map_err(|err| public_error::commit(&err))
            },
            move |rail, undone, cx| {
                let typed = rail.state.read(cx).commit_message(&done_root);
                let message = [undone, typed].join("\n\n").trim().to_owned();
                rail.set_commit_message(&done_root, message, cx);
                rail.say("Undid the last commit. Its changes are staged.", cx);
            },
            cx,
        );
        if started {
            self.git.more_menu_root = None;
        }
    }
}

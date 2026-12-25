//! Questions about a repository, asked under its Commit button or its row.

use std::path::PathBuf;

use gpui::{
    AnyElement, App, Context, FocusHandle, MouseDownEvent, SharedString, Window, div, prelude::*,
    px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Input;
use gpui_component::{Disableable as _, Sizable as _, h_flex, v_flex};
use sage_domain::file_operations::GitFileMutationAction;
use sage_domain::repository::{GitRecentCommit, RootRepositoryStatus};
use sage_domain::resource::ResourceRef;

use sage_git::stash::Stash;
use sage_workspace::resource_trash::TRASH_NAME;

use crate::runtime::ProjectWorktree;
use crate::shell::DismissOverlay;
use crate::theme::SagePalette;

use crate::ui::first_click;

use super::git_rules::{ExclusiveSequence, Transport, has_staged_changes};
use super::rail::EditorRail;
use super::rail_git::GitRailState;
use super::rail_git_tree::is_root_truncated;

#[derive(Clone)]
pub(super) struct Resolution {
    pub(super) file: ResourceRef,
    pub(super) action: GitFileMutationAction,
    pub(super) version: &'static str,
}

#[derive(Clone)]
pub(super) enum Question {
    StageAll(Option<Transport>),
    DiscardAll,
    Resolve(Resolution),
    Amend(GitRecentCommit),
    Abort(ExclusiveSequence),
    Switch(String),
    OpenWorktree(ProjectWorktree),
    Stash,
    DropStash(Stash),
    CreateWorktree,
    DeleteWorktree(ProjectWorktree, Option<String>),
    DeleteEmptyFolder(PathBuf),
    Sync { remote: String },
}

impl Question {
    pub(super) const fn is_about_repository(&self) -> bool {
        matches!(
            self,
            Self::Switch(_)
                | Self::OpenWorktree(_)
                | Self::Stash
                | Self::DropStash(_)
                | Self::CreateWorktree
                | Self::DeleteWorktree(..)
                | Self::DeleteEmptyFolder(_)
        )
    }

    fn text(&self, root: &RootRepositoryStatus, new_message: bool) -> String {
        match self {
            Self::StageAll(_) => "No staged changes. Stage all and commit?".into(),
            Self::DiscardAll => {
                "Discard the changes in all tracked files? Staged changes and new files stay."
                    .into()
            }
            Self::Resolve(resolution) => {
                let (file, version) = (&resolution.file.relative_path, resolution.version);
                match resolution.action {
                    GitFileMutationAction::MarkResolved => {
                        format!("“{file}” still has conflict marks. Mark it as resolved?")
                    }
                    _ => format!(
                        "“{file}” is not as Git left it. Replace it with {version}? The file as it is now goes to the {TRASH_NAME}."
                    ),
                }
            }
            Self::Amend(last) => {
                let last = &last.subject;
                let change = match (has_staged_changes(root), new_message) {
                    (true, true) => {
                        format!("Add the staged files to “{last}” and give it the new message?")
                    }
                    (true, false) => format!("Add the staged files to “{last}”?"),
                    (false, _) if is_root_truncated(root) => format!(
                        "Give “{last}” the new message? Staged files that are not listed go in too."
                    ),
                    (false, _) => format!("Give “{last}” the new message?"),
                };
                format!("{change} The commit as it is now is lost.")
            }
            Self::Abort(sequence) => format!(
                "Abort the {}? Conflicts you resolved in it are lost.",
                sequence.label()
            ),
            Self::Switch(branch) => format!(
                "Switch to “{branch}”? Your changes go along. Git refuses when they don't fit."
            ),
            Self::OpenWorktree(shown) => format!(
                "“{}” is open in the worktree “{}”.",
                shown.worktree.branch.as_deref().unwrap_or_default(),
                shown.name()
            ),
            Self::Stash => {
                "Stash all changes? Staged and new files too. The folder is clean afterwards."
                    .into()
            }
            Self::DropStash(stash) => {
                format!("Drop “{}”? The changes in it are lost.", stash.message)
            }
            Self::CreateWorktree => {
                "Create a worktree: a second folder with its own branch.".into()
            }
            Self::DeleteWorktree(shown, _) if shown.worktree.missing => format!(
                "The folder of “{}” is gone. Remove it from the list? If it is on a drive that is not connected, connect the drive first.",
                shown.name()
            ),
            Self::DeleteWorktree(shown, Some(unsaved)) => format!(
                "Delete the folder of “{}”? {unsaved} Sage keeps the folder until that is solved.",
                shown.name()
            ),
            Self::DeleteWorktree(shown, None) => format!(
                "Delete the folder of “{}”? Files that Git ignores in it, such as builds or .env, are deleted too. The branch stays.",
                shown.name()
            ),
            Self::DeleteEmptyFolder(folder) => format!(
                "The worktree is deleted, but another program still uses its empty folder {}. Close that program, then delete the folder.",
                folder.display()
            ),
            Self::Sync { remote } => {
                let branch = root.branch.as_deref().unwrap_or_default();
                format!("This pulls and pushes commits from and to “{remote}/{branch}”.")
            }
        }
    }

    fn lasting_answer(&self) -> Option<(&'static str, &'static str, bool)> {
        match self {
            Self::StageAll(_) => Some(("Always", "git.enableSmartCommit", true)),
            Self::Sync { .. } => Some(("Sync, Don't Ask Again", "git.confirmSync", false)),
            _ => None,
        }
    }

    fn answer(self, rail: &mut EditorRail, root_id: String, cx: &mut Context<EditorRail>) {
        let (git, state) = (&mut rail.git, &rail.state);
        match self {
            Self::StageAll(then) => {
                let message = git.message(&root_id, cx);
                git.commit_root(state, root_id, message, then, true, cx);
            }
            Self::DiscardAll => git.discard_all_safe_in_root(state, root_id, cx),
            Self::Resolve(resolution) => git.resolve_conflict(state, resolution, true, cx),
            Self::Amend(last) => git.amend(state, root_id, last.sha, cx),
            Self::Abort(sequence) => git.abort_sequence(state, root_id, sequence, cx),
            Self::Switch(branch) => git.checkout_branch(state, root_id, branch, cx),
            Self::OpenWorktree(shown) => rail.open_worktree(&shown, cx),
            Self::Stash => git.save_stash(state, root_id, cx),
            Self::DropStash(stash) => git.drop_stash(state, root_id, stash.oid, cx),
            Self::CreateWorktree => git.create_worktree(state, root_id, cx),
            Self::DeleteWorktree(shown, _) => rail.delete_worktree(root_id, shown, true, cx),
            Self::DeleteEmptyFolder(folder) => rail.delete_empty_folder(root_id, folder, cx),
            Self::Sync { remote } => {
                git.run_transport(state, root_id, remote, Transport::Sync, cx);
            }
        }
    }

    fn label(&self) -> SharedString {
        match self {
            Self::StageAll(_) => "Stage & Commit".into(),
            Self::DiscardAll => "Discard All".into(),
            Self::Resolve(resolution) => match resolution.action {
                GitFileMutationAction::MarkResolved => "Mark as Resolved".into(),
                _ => "Replace".into(),
            },
            Self::Amend(_) => "Amend".into(),
            Self::Abort(sequence) => format!("Abort {}", sequence.label()).into(),
            Self::Switch(_) => "Switch".into(),
            Self::OpenWorktree(_) => "Open Worktree".into(),
            Self::Stash => "Stash".into(),
            Self::DropStash(_) => "Drop".into(),
            Self::CreateWorktree => "Create Worktree".into(),
            Self::DeleteWorktree(..) => "Delete Worktree".into(),
            Self::DeleteEmptyFolder(_) => "Delete Folder".into(),
            Self::Sync { .. } => "Sync".into(),
        }
    }
}

impl GitRailState {
    pub(super) fn ask(
        &mut self,
        root_id: String,
        question: Question,
        cx: &mut Context<EditorRail>,
    ) {
        self.confirm_discard = None;
        self.question = Some((root_id, question));
        self.question_opens = true;
        cx.notify();
    }

    pub(super) fn ask_to_discard(
        &mut self,
        row_id: String,
        window: &mut Window,
        cx: &mut Context<EditorRail>,
    ) {
        self.question = None;
        self.list.scroll_to(row_id.clone());
        self.confirm_discard = Some(row_id);
        self.focus_before_question = window.focused(cx);
        window.focus(&self.question_focus, cx);
        cx.notify();
    }

    pub(super) fn focus_new_question(&mut self, window: &mut Window, cx: &mut Context<EditorRail>) {
        if !std::mem::take(&mut self.question_opens) {
            return;
        }
        self.focus_before_question = window.focused(cx);
        let field = match self.question {
            Some((_, Question::Stash)) => &self.stash_message,
            Some((_, Question::CreateWorktree)) => &self.worktrees.branch,
            _ => return window.focus(&self.question_focus, cx),
        };
        field.update(cx, |field, cx| field.focus(window, cx));
    }

    fn return_focus(&mut self, window: &mut Window, cx: &mut Context<EditorRail>) {
        if let Some(focus) = self.focus_before_question.take() {
            window.focus(&focus, cx);
        }
    }

    pub(super) fn cancel_question(&mut self, window: &mut Window, cx: &mut Context<EditorRail>) {
        self.question = None;
        self.confirm_discard = None;
        self.return_focus(window, cx);
        cx.notify();
    }
}

pub(super) fn keep_in_question(
    focus: &FocusHandle,
) -> impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static {
    let focus = focus.clone();
    move |_, window, cx| {
        if !window.default_prevented() {
            window.focus(&focus, cx);
            window.prevent_default();
        }
    }
}

pub(super) fn render_question(
    git: &GitRailState,
    root: &RootRepositoryStatus,
    p: SagePalette,
    cx: &mut Context<EditorRail>,
) -> Option<AnyElement> {
    let (root_id, question) = git.question.clone()?;
    if root_id != root.root_id {
        return None;
    }
    let loses_work = !matches!(
        question,
        Question::StageAll(_)
            | Question::Switch(_)
            | Question::OpenWorktree(_)
            | Question::Stash
            | Question::CreateWorktree
            | Question::Sync { .. }
    );
    let inputs = match question {
        Question::Stash => vec![&git.stash_message],
        Question::CreateWorktree => vec![&git.worktrees.branch, &git.worktrees.folder],
        _ => Vec::new(),
    };
    let inputs = inputs
        .into_iter()
        .map(|input| Input::new(input).small().text_size(px(13.0)));
    let (background, border) = if loses_work {
        (p.danger_surface, p.danger)
    } else {
        (p.subcard, p.hairline_strong)
    };
    let text = question.text(root, !git.message(&root_id, cx).is_empty());
    let label = question.label();
    let always = question.lasting_answer().map(|(label, key, value)| {
        let (question, root_id) = (question.clone(), root_id.clone());
        Button::new("scm-question-always")
            .xsmall()
            .ghost()
            .disabled(git.busy)
            .label(label)
            .on_click(first_click(cx.listener(move |rail, _, window, cx| {
                rail.git.return_focus(window, cx);
                rail.state.update(cx, |state, cx| {
                    state.save_editor_setting(key, value.into(), cx);
                });
                question.clone().answer(rail, root_id.clone(), cx);
            })))
    });
    let safe_button = |button: Button| button.track_focus(&git.question_focus);
    let ok = Button::new("scm-question-ok")
        .debug_selector(|| "scm-question-ok".to_owned())
        .xsmall()
        .map(|ok| {
            if loses_work {
                ok.danger()
            } else {
                safe_button(ok.primary())
            }
        })
        .disabled(git.busy)
        .label(label)
        .on_click(first_click(cx.listener(move |rail, _, window, cx| {
            rail.git.return_focus(window, cx);
            question.clone().answer(rail, root_id.clone(), cx);
        })));
    let cancel = Button::new("scm-question-cancel")
        .xsmall()
        .ghost()
        .when(loses_work, safe_button)
        .label("Cancel")
        .on_click(first_click(cx.listener(|rail, _, window, cx| {
            rail.git.cancel_question(window, cx)
        })));
    Some(
        v_flex()
            .on_any_mouse_down(keep_in_question(&git.question_focus))
            .on_action(cx.listener(|rail, _: &DismissOverlay, window, cx| {
                rail.git.cancel_question(window, cx);
            }))
            .p_1p5()
            .gap_1()
            .rounded(px(6.0))
            .bg(background)
            .border_1()
            .border_color(border)
            .child(div().text_xs().text_color(p.text_primary).child(text))
            .children(inputs)
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_1()
                    .child(ok)
                    .children(always)
                    .child(cancel),
            )
            .into_any_element(),
    )
}

//! Questions about a repository, asked under its Commit button.

use gpui::{AnyElement, Context, SharedString, div, prelude::*, px};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Disableable as _, Sizable as _, h_flex, v_flex};
use sage_domain::repository::{GitRecentCommit, RootRepositoryStatus};

use crate::theme::SagePalette;

use super::git_rules::{ExclusiveSequence, Transport, has_staged_changes};
use super::rail::EditorRail;
use super::rail_git::GitRailState;

#[derive(Clone)]
pub(super) enum Question {
    StageAll(Option<Transport>),
    DiscardAll,
    Amend(GitRecentCommit),
    Abort(ExclusiveSequence),
}

impl Question {
    fn text(&self, staged: bool, new_message: bool) -> String {
        match self {
            Self::StageAll(_) => "No staged changes. Stage all and commit?".into(),
            Self::DiscardAll => {
                "Discard the changes in all tracked files? Staged changes and new files stay."
                    .into()
            }
            Self::Amend(last) => {
                let last = &last.subject;
                let change = match (staged, new_message) {
                    (true, true) => {
                        format!("Add the staged files to “{last}” and give it the new message?")
                    }
                    (true, false) => format!("Add the staged files to “{last}”?"),
                    (false, _) => format!("Give “{last}” the new message?"),
                };
                format!("{change} The commit as it is now is lost.")
            }
            Self::Abort(sequence) => format!(
                "Abort the {}? Conflicts you resolved in it are lost.",
                sequence.label()
            ),
        }
    }

    fn label(&self) -> SharedString {
        match self {
            Self::StageAll(_) => "Stage & Commit".into(),
            Self::DiscardAll => "Discard All".into(),
            Self::Amend(_) => "Amend".into(),
            Self::Abort(sequence) => format!("Abort {}", sequence.label()).into(),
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
    let loses_work = !matches!(question, Question::StageAll(_));
    let (background, border) = if loses_work {
        (p.danger_surface, p.danger)
    } else {
        (p.subcard, p.hairline_strong)
    };
    let text = question.text(
        has_staged_changes(root),
        !git.message(&root_id, cx).is_empty(),
    );
    let ok = Button::new("scm-question-ok")
        .debug_selector(|| "scm-question-ok".to_owned())
        .xsmall()
        .map(|ok| {
            if loses_work {
                ok.danger()
            } else {
                ok.primary()
            }
        })
        .disabled(git.busy)
        .label(question.label())
        .on_click(cx.listener(move |rail, _, _, cx| {
            let (git, state, root_id) = (&mut rail.git, &rail.state, root_id.clone());
            match &question {
                Question::StageAll(then) => git.commit_root(state, root_id, *then, true, cx),
                Question::DiscardAll => git.discard_all_safe_in_root(state, root_id, cx),
                Question::Amend(last) => git.amend(state, root_id, last.sha.clone(), cx),
                Question::Abort(sequence) => git.abort_sequence(state, root_id, *sequence, cx),
            }
        }));
    let cancel = Button::new("scm-question-cancel")
        .xsmall()
        .ghost()
        .label("Cancel")
        .on_click(cx.listener(|rail, _, _, cx| {
            rail.git.question = None;
            cx.notify();
        }));
    Some(
        v_flex()
            .p_1p5()
            .gap_1()
            .rounded(px(6.0))
            .bg(background)
            .border_1()
            .border_color(border)
            .child(div().text_xs().text_color(p.text_primary).child(text))
            .child(h_flex().gap_1().child(ok).child(cancel))
            .into_any_element(),
    )
}

//! Contextual Source Control file row renderer with per-group stage/unstage/discard/conflict actions.

use gpui::{AnyElement, Context, FontWeight, SharedString, div, prelude::*, px};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Disableable as _, IconName, Sizable as _, h_flex, v_flex};
use sage_domain::file_operations::GitFileMutationAction;
use sage_domain::repository::FileChange;
use sage_domain::resource::ResourceRef;
use sage_git::diff::GitDiffScope;

use crate::theme::SagePalette;

use super::git_rules::{is_safe_discard, status_badge_for_field};
use super::rail::{EditorRail, EditorRailEvent};
use super::rail_git::{GitRailState, discard_key};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ChangeGroupKind {
    Conflicts,
    Staged,
    UnstagedTracked,
    Untracked,
}

#[expect(
    clippy::too_many_arguments,
    reason = "Per-group contextual git file row"
)]
pub(super) fn render_change_row(
    git: &GitRailState,
    root_idx: usize,
    group_key: &'static str,
    idx: usize,
    ch: &FileChange,
    kind: ChangeGroupKind,
    indent_depth: usize,
    active_res: Option<&ResourceRef>,
    p: SagePalette,
    cx: &mut Context<EditorRail>,
) -> AnyElement {
    let nested_in_folder = indent_depth > 0;
    let key = format!("{group_key}:{}", discard_key(&ch.resource));
    let confirming = git.confirm_discard.as_deref() == Some(key.as_str());
    let is_active = active_res == Some(&ch.resource);
    let badge = match kind {
        ChangeGroupKind::Conflicts => "!",
        ChangeGroupKind::Staged => status_badge_for_field(&ch.index_status),
        ChangeGroupKind::UnstagedTracked | ChangeGroupKind::Untracked => {
            status_badge_for_field(&ch.worktree_status)
        }
    };
    let badge_color = match badge {
        "A" | "U" => p.success,
        "D" | "!" => p.danger,
        "R" | "C" => p.accent_text,
        _ => p.warning,
    };
    let (name, dir) = ch
        .resource
        .relative_path
        .rsplit_once('/')
        .map_or((ch.resource.relative_path.as_str(), ""), |(d, f)| (f, d));
    let scope = match kind {
        ChangeGroupKind::Staged => Some(GitDiffScope::Staged),
        ChangeGroupKind::UnstagedTracked | ChangeGroupKind::Untracked => {
            Some(GitDiffScope::Unstaged)
        }
        ChangeGroupKind::Conflicts => None,
    };
    let (res_open, res_file, res_act, res_disc) = (
        ch.resource.clone(),
        ch.resource.clone(),
        ch.resource.clone(),
        ch.resource.clone(),
    );
    let id_prefix = format!("scm-{root_idx}-{group_key}-{idx}");

    let label = h_flex()
        .id(SharedString::from(format!("{id_prefix}-open")))
        .flex_1()
        .min_w_0()
        .gap_1()
        .items_center()
        .cursor_pointer()
        .on_click(cx.listener(move |this, _, _, cx| {
            if kind == ChangeGroupKind::Conflicts {
                let r = res_open.clone();
                this.state.update(cx, |st, cx| st.open_file_tab(r, cx));
            } else {
                cx.emit(EditorRailEvent::OpenScopedDiff(res_open.clone(), scope));
            }
        }))
        .child(
            div()
                .w(px(13.0))
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(badge_color)
                .flex_shrink_0()
                .child(badge),
        )
        .child(
            div()
                .text_xs()
                .text_color(p.text_primary)
                .truncate()
                .child(name.to_owned()),
        )
        .when(!nested_in_folder && !dir.is_empty(), |r| {
            r.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(10.5))
                    .text_color(p.text_dim)
                    .truncate()
                    .child(dir.to_owned()),
            )
        });

    if confirming {
        let is_untracked = kind == ChangeGroupKind::Untracked;
        return v_flex()
            .mx_1()
            .px_2()
            .py_1()
            .gap_1()
            .rounded(px(6.0))
            .bg(p.danger_surface)
            .border_1()
            .border_color(p.danger)
            .child(h_flex().w_full().child(label))
            .child(
                h_flex()
                    .justify_between()
                    .child(div().text_xs().text_color(p.danger).child(if is_untracked {
                        "Trash file?"
                    } else {
                        "Discard?"
                    }))
                    .child(
                        h_flex()
                            .gap_1()
                            .child(
                                Button::new(SharedString::from(format!("{id_prefix}-ok")))
                                    .xsmall()
                                    .danger()
                                    .disabled(git.busy)
                                    .label("Confirm")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if is_untracked {
                                            this.git.trash_untracked_file(
                                                &this.state,
                                                res_disc.clone(),
                                                cx,
                                            );
                                        } else {
                                            this.git.git_mutate(
                                                &this.state,
                                                res_disc.clone(),
                                                GitFileMutationAction::Discard,
                                                cx,
                                            );
                                        }
                                    })),
                            )
                            .child(
                                Button::new(SharedString::from(format!("{id_prefix}-no")))
                                    .xsmall()
                                    .ghost()
                                    .label("Cancel")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.git.confirm_discard = None;
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .into_any_element();
    }

    let actions = render_row_actions(git, ch, kind, &id_prefix, &key, res_act, res_file, cx);
    let indent_px = 4.0 + indent_depth as f32 * 14.0;
    h_flex()
        .mr_1()
        .ml(px(indent_px))
        .px_2()
        .py_0p5()
        .gap_1()
        .rounded(px(6.0))
        .when(is_active, |d| d.bg(p.row_selected))
        .hover(move |s| s.bg(p.row_hover))
        .child(label)
        .child(actions)
        .into_any_element()
}

#[expect(clippy::too_many_arguments, reason = "Contextual row action icons")]
fn render_row_actions(
    git: &GitRailState,
    ch: &FileChange,
    kind: ChangeGroupKind,
    id_prefix: &str,
    key: &str,
    res_act: ResourceRef,
    res_file: ResourceRef,
    cx: &mut Context<EditorRail>,
) -> impl IntoElement {
    let mut actions = h_flex().gap_0p5().flex_shrink_0();
    match kind {
        ChangeGroupKind::Conflicts => {
            let r_theirs = res_act.clone();
            actions = actions
                .child(
                    Button::new(SharedString::from(format!("{id_prefix}-ours")))
                        .xsmall()
                        .ghost()
                        .compact()
                        .disabled(git.busy)
                        .label("Ours")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.git.git_mutate(
                                &this.state,
                                res_act.clone(),
                                GitFileMutationAction::KeepOurs,
                                cx,
                            );
                        })),
                )
                .child(
                    Button::new(SharedString::from(format!("{id_prefix}-theirs")))
                        .xsmall()
                        .ghost()
                        .compact()
                        .disabled(git.busy)
                        .label("Theirs")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.git.git_mutate(
                                &this.state,
                                r_theirs.clone(),
                                GitFileMutationAction::KeepTheirs,
                                cx,
                            );
                        })),
                );
        }
        ChangeGroupKind::Staged => {
            actions = actions.child(
                Button::new(SharedString::from(format!("{id_prefix}-unstage")))
                    .xsmall()
                    .ghost()
                    .compact()
                    .disabled(git.busy)
                    .icon(IconName::Minus)
                    .tooltip("Unstage")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.git.git_mutate(
                            &this.state,
                            res_act.clone(),
                            GitFileMutationAction::Unstage,
                            cx,
                        );
                    })),
            );
        }
        ChangeGroupKind::UnstagedTracked => {
            actions = actions.child(
                Button::new(SharedString::from(format!("{id_prefix}-stage")))
                    .xsmall()
                    .ghost()
                    .compact()
                    .disabled(git.busy)
                    .icon(IconName::Plus)
                    .tooltip("Stage")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.git.git_mutate(
                            &this.state,
                            res_act.clone(),
                            GitFileMutationAction::Stage,
                            cx,
                        );
                    })),
            );
            if is_safe_discard(ch) {
                let k = key.to_owned();
                actions = actions.child(
                    Button::new(SharedString::from(format!("{id_prefix}-disc")))
                        .xsmall()
                        .ghost()
                        .compact()
                        .disabled(git.busy)
                        .icon(IconName::Undo2)
                        .tooltip("Discard")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.git.confirm_discard = Some(k.clone());
                            cx.notify();
                        })),
                );
            }
        }
        ChangeGroupKind::Untracked => {
            let k = key.to_owned();
            actions = actions
                .child(
                    Button::new(SharedString::from(format!("{id_prefix}-stage")))
                        .xsmall()
                        .ghost()
                        .compact()
                        .disabled(git.busy)
                        .icon(IconName::Plus)
                        .tooltip("Stage Untracked")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.git.git_mutate(
                                &this.state,
                                res_act.clone(),
                                GitFileMutationAction::Stage,
                                cx,
                            );
                        })),
                )
                .child(
                    Button::new(SharedString::from(format!("{id_prefix}-trash")))
                        .xsmall()
                        .ghost()
                        .compact()
                        .disabled(git.busy)
                        .icon(IconName::Delete)
                        .tooltip("Move to Trash")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.git.confirm_discard = Some(k.clone());
                            cx.notify();
                        })),
                );
        }
    }
    actions.child(
        Button::new(SharedString::from(format!("{id_prefix}-file")))
            .xsmall()
            .ghost()
            .compact()
            .icon(IconName::FileText)
            .tooltip("Open File")
            .on_click(cx.listener(move |this, _, _, cx| {
                let r = res_file.clone();
                this.state.update(cx, |st, cx| st.open_file_tab(r, cx));
            })),
    )
}

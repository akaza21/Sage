//! More Actions of a repository: pull, fetch, push, stage, discard, and the recent commits.

use gpui::{AnyElement, Context, FontWeight, SharedString, div, prelude::*, px};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Disableable as _, Sizable as _, h_flex};
use sage_domain::file_operations::GitFileMutationAction;
use sage_domain::repository::RootRepositoryStatus;
use sage_domain::resource::ResourceRef;

use crate::popover::{popover_surface, render_anchored_popover};
use crate::theme::SagePalette;

use super::git_rules::{
    Transport, can_change_last_commit, current_local_branch, has_conflicts, is_safe_discard,
    partition_root_changes, push_remote, visible_remotes,
};
use super::rail::EditorRail;
use super::rail_git::GitRailState;
use super::rail_git_questions::Question;
use crate::ui::{copy_and_toast, first_click};

pub(super) fn render_more_drawer(
    git: &GitRailState,
    root: &RootRepositoryStatus,
    p: SagePalette,
    cx: &mut Context<EditorRail>,
) -> AnyElement {
    let rid = root.root_id.clone();
    let show_commits = git.recent_commits_root.as_deref() == Some(rid.as_str());
    let remotes = visible_remotes(&root.remotes);
    let can_remote = !git.busy && !root.truncated && !has_conflicts(root);
    let has_branch = current_local_branch(root.branch.as_deref()).is_some();
    let has_safe_discard = !root.truncated && root.changes.iter().any(is_safe_discard);

    let mut panel = popover_surface(&p).w(px(240.0)).p_2().gap_1();

    if show_commits {
        panel = panel.child(
            h_flex()
                .justify_between()
                .items_center()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.text_secondary)
                        .child("Recent commits"),
                )
                .child(
                    Button::new("scm-commits-back")
                        .xsmall()
                        .ghost()
                        .label("Back")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.git.recent_commits_root = None;
                            cx.notify();
                        })),
                ),
        );
        if root.recent_commits.is_empty() {
            panel = panel.child(
                div()
                    .text_xs()
                    .text_color(p.text_muted)
                    .child("No commits yet."),
            );
        } else {
            for (idx, c) in root.recent_commits.iter().take(12).enumerate() {
                let short: String = c.sha.chars().take(7).collect();
                let full_sha = c.sha.clone();
                panel = panel.child(
                    h_flex()
                        .id(SharedString::from(format!("scm-rc-{idx}")))
                        .px_1p5()
                        .py_0p5()
                        .gap_1p5()
                        .rounded(px(5.0))
                        .cursor_pointer()
                        .hover(move |s| s.bg(p.row_hover))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            copy_and_toast(&this.state, full_sha.clone(), "Copied commit SHA.", cx);
                        }))
                        .child(
                            div()
                                .text_size(px(10.5))
                                .text_color(p.accent_text)
                                .flex_shrink_0()
                                .child(short),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_xs()
                                .text_color(p.text_secondary)
                                .truncate()
                                .child(c.subject.clone()),
                        ),
                );
            }
        }
    } else {
        let rid_pull = rid.clone();
        panel = panel.child(
            Button::new("scm-m-pull")
                .xsmall()
                .ghost()
                .w_full()
                .disabled(!can_remote || root.upstream.is_none())
                .label("Pull (Fast-Forward)")
                .on_click(first_click(cx.listener(move |this, _, _, cx| {
                    this.git.pull_root(&this.state, rid_pull.clone(), cx);
                }))),
        );
        for (r_idx, remote) in remotes.into_iter().enumerate() {
            let (r_f, rem_f) = (rid.clone(), remote.clone());
            let (r_p, rem_p) = (rid.clone(), remote.clone());
            panel = panel.child(
                h_flex()
                    .gap_1()
                    .child(
                        Button::new(SharedString::from(format!("scm-fetch-{r_idx}")))
                            .xsmall()
                            .ghost()
                            .flex_1()
                            .disabled(!can_remote)
                            .label(format!("Fetch {remote}"))
                            .on_click(first_click(cx.listener(move |this, _, _, cx| {
                                this.git.remote_transport(
                                    &this.state,
                                    r_f.clone(),
                                    rem_f.clone(),
                                    Transport::Fetch,
                                    cx,
                                );
                            }))),
                    )
                    .child(
                        Button::new(SharedString::from(format!("scm-push-{r_idx}")))
                            .xsmall()
                            .ghost()
                            .flex_1()
                            .disabled(!can_remote || !has_branch)
                            .label(format!("Push {remote}"))
                            .on_click(first_click(cx.listener(move |this, _, _, cx| {
                                this.git.remote_transport(
                                    &this.state,
                                    r_p.clone(),
                                    rem_p.clone(),
                                    Transport::Push,
                                    cx,
                                );
                            }))),
                    ),
            );
        }
        let parts = partition_root_changes(&root.changes);
        for (label, files, action) in [
            (
                "Stage All Changes",
                &parts.unstaged,
                GitFileMutationAction::Stage,
            ),
            (
                "Unstage All Changes",
                &parts.staged,
                GitFileMutationAction::Unstage,
            ),
        ] {
            let resources: Vec<ResourceRef> =
                files.iter().map(|change| change.resource.clone()).collect();
            let root_id = rid.clone();
            panel = panel.child(
                Button::new(label)
                    .xsmall()
                    .ghost()
                    .w_full()
                    .disabled(git.busy || resources.is_empty())
                    .label(label)
                    .on_click(first_click(cx.listener(move |rail, _, _, cx| {
                        rail.git.more_menu_root = None;
                        let (root_id, resources) = (root_id.clone(), resources.clone());
                        rail.git
                            .change_files(&rail.state, root_id, resources, action, cx);
                    }))),
            );
        }
        if has_safe_discard {
            let rid_da = rid.clone();
            panel = panel.child(
                Button::new("scm-m-discall")
                    .xsmall()
                    .ghost()
                    .w_full()
                    .disabled(git.busy)
                    .label("Discard All Changes…")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.git.more_menu_root = None;
                        this.git.ask(rid_da.clone(), Question::DiscardAll, cx);
                    })),
            );
        }
        let can_stash = !git.busy && !root.changes.is_empty() && !has_conflicts(root);
        let stash_root = rid.clone();
        let latest = git.stashes(&rid).first().map(|stash| stash.oid.clone());
        let pop_root = rid.clone();
        panel = panel
            .child(
                Button::new("scm-m-stash")
                    .debug_selector(|| "scm-menu-stash".to_owned())
                    .xsmall()
                    .ghost()
                    .w_full()
                    .disabled(!can_stash)
                    .label("Stash Changes…")
                    .on_click(cx.listener(move |rail, _, window, cx| {
                        rail.git.more_menu_root = None;
                        rail.git.ask_to_stash(stash_root.clone(), window, cx);
                    })),
            )
            .child(
                Button::new("scm-m-pop")
                    .xsmall()
                    .ghost()
                    .w_full()
                    .disabled(git.busy || latest.is_none())
                    .label("Pop Latest Stash")
                    .on_click(first_click(cx.listener(move |rail, _, _, cx| {
                        rail.git.more_menu_root = None;
                        if let Some(oid) = latest.clone() {
                            let root_id = pop_root.clone();
                            rail.git.restore_stash(&rail.state, root_id, oid, false, cx);
                        }
                    }))),
            );
        let sync = push_remote(root).filter(|_| can_remote);
        let sync_root = rid.clone();
        panel = panel.child(
            Button::new("scm-m-sync")
                .xsmall()
                .ghost()
                .w_full()
                .disabled(sync.is_none())
                .label("Sync")
                .on_click(first_click(cx.listener(move |rail, _, _, cx| {
                    if let Some(remote) = sync.clone() {
                        let root_id = sync_root.clone();
                        rail.git.remote_transport(
                            &rail.state,
                            root_id,
                            remote,
                            Transport::Sync,
                            cx,
                        );
                    }
                }))),
        );
        if let Some(last) = root.recent_commits.first() {
            let (root_id, sha) = (rid.clone(), last.sha.clone());
            panel = panel.child(
                Button::new("scm-m-undo")
                    .debug_selector(|| "scm-undo-commit".to_owned())
                    .xsmall()
                    .ghost()
                    .w_full()
                    .disabled(git.busy || !can_change_last_commit(root))
                    .label("Undo Last Commit")
                    .on_click(first_click(cx.listener(move |rail, _, _, cx| {
                        let (root_id, sha) = (root_id.clone(), sha.clone());
                        rail.git.undo_last_commit(&rail.state, root_id, sha, cx);
                    }))),
            );
        }
        let rid_rc = rid.clone();
        panel = panel.child(
            Button::new("scm-m-commits")
                .xsmall()
                .ghost()
                .w_full()
                .label(format!("Recent Commits ({})", root.recent_commits.len()))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.git.recent_commits_root = Some(rid_rc.clone());
                    cx.notify();
                })),
        );
    }
    let dismiss_ent = cx.entity();
    render_anchored_popover(
        format!("scm-more-{rid}"),
        div().absolute().top_full().right(px(8.0)).mt(px(4.0)),
        panel.into_any_element(),
        move |cx| {
            dismiss_ent.update(cx, |this, cx| {
                let open = this.git.more_menu_root.take().is_some();
                if open {
                    this.git.recent_commits_root = None;
                    cx.notify();
                }
                open
            })
        },
        cx,
    )
}

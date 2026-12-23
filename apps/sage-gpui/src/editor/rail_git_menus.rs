//! More Actions of a repository: pull, fetch, push, stage, discard, and the recent commits.

use gpui::{AnyElement, Context, FontWeight, SharedString, Window, div, prelude::*, px};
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
        let root_id = rid.clone();
        let can_pull = can_remote && root.upstream.is_some();
        let pull = menu_button(
            "scm-m-pull",
            "Pull (Fast-Forward)",
            can_pull,
            cx,
            move |rail, _, cx| rail.git.pull_root(&rail.state, root_id.clone(), cx),
        );
        panel = panel.child(pull);
        for (index, remote) in remotes.into_iter().enumerate() {
            let mut transport = |id: &str, label: &str, can_run, transport: Transport| {
                let (root_id, remote) = (rid.clone(), remote.clone());
                let (id, label) = (format!("{id}-{index}"), format!("{label} {remote}"));
                let button = menu_button(id, label, can_run, cx, move |rail, _, cx| {
                    let (root_id, remote) = (root_id.clone(), remote.clone());
                    rail.git
                        .remote_transport(&rail.state, root_id, remote, transport, cx);
                });
                div().flex_1().min_w_0().child(button)
            };
            let can_push = can_remote && has_branch;
            let fetch = transport("scm-fetch", "Fetch", can_remote, Transport::Fetch);
            let push = transport("scm-push", "Push", can_push, Transport::Push);
            panel = panel.child(h_flex().gap_1().child(fetch).child(push));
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
            let can_run = !git.busy && !resources.is_empty();
            let change = menu_button(label, label, can_run, cx, move |rail, _, cx| {
                rail.git.more_menu_root = None;
                let (root_id, resources) = (root_id.clone(), resources.clone());
                rail.git
                    .change_files(&rail.state, root_id, resources, action, cx);
            });
            panel = panel.child(change);
        }
        if has_safe_discard {
            let root_id = rid.clone();
            let label = "Discard All Changes…";
            let discard = menu_button("scm-m-discall", label, !git.busy, cx, move |rail, _, cx| {
                rail.git.more_menu_root = None;
                rail.git.ask(root_id.clone(), Question::DiscardAll, cx);
            });
            panel = panel.child(discard);
        }
        let can_stash = !git.busy && !root.changes.is_empty() && !has_conflicts(root);
        let root_id = rid.clone();
        let stash = menu_button(
            "scm-menu-stash",
            "Stash Changes…",
            can_stash,
            cx,
            move |rail, window, cx| {
                rail.git.more_menu_root = None;
                rail.git.ask_to_stash(root_id.clone(), window, cx);
            },
        );
        let latest = git.stashes(&rid).first().map(|stash| stash.oid.clone());
        let can_pop = !git.busy && latest.is_some();
        let root_id = rid.clone();
        let pop = menu_button(
            "scm-m-pop",
            "Pop Latest Stash",
            can_pop,
            cx,
            move |rail, _, cx| {
                rail.git.more_menu_root = None;
                if let Some(oid) = latest.clone() {
                    rail.git
                        .restore_stash(&rail.state, root_id.clone(), oid, false, cx);
                }
            },
        );
        let remote = push_remote(root).filter(|_| can_remote);
        let root_id = rid.clone();
        let sync = menu_button(
            "scm-m-sync",
            "Sync",
            remote.is_some(),
            cx,
            move |rail, _, cx| {
                if let Some(remote) = remote.clone() {
                    let root_id = root_id.clone();
                    rail.git
                        .remote_transport(&rail.state, root_id, remote, Transport::Sync, cx);
                }
            },
        );
        panel = panel.child(stash).child(pop).child(sync);
        if let Some(last) = root.recent_commits.first() {
            let (root_id, sha) = (rid.clone(), last.sha.clone());
            let can_undo = !git.busy && can_change_last_commit(root);
            let label = "Undo Last Commit";
            let undo = menu_button(
                "scm-undo-commit",
                label,
                can_undo,
                cx,
                move |rail, _, cx| {
                    let (root_id, sha) = (root_id.clone(), sha.clone());
                    rail.git.undo_last_commit(&rail.state, root_id, sha, cx);
                },
            );
            panel = panel.child(undo);
        }
        let root_id = rid.clone();
        let label = format!("Recent Commits ({})", root.recent_commits.len());
        let commits = menu_button("scm-m-commits", label, true, cx, move |rail, _, cx| {
            rail.git.recent_commits_root = Some(root_id.clone());
            cx.notify();
        });
        panel = panel.child(commits);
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

fn menu_button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    can_run: bool,
    cx: &Context<EditorRail>,
    run: impl Fn(&mut EditorRail, &mut Window, &mut Context<EditorRail>) + 'static,
) -> AnyElement {
    let id = id.into();
    let selector = id.to_string();
    Button::new(id)
        .debug_selector(move || selector)
        .xsmall()
        .ghost()
        .w_full()
        .disabled(!can_run)
        .label(label)
        .on_click(first_click(cx.listener(move |rail, _, window, cx| {
            run(rail, window, cx);
        })))
        .into_any_element()
}

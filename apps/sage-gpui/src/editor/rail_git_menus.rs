//! More Actions of a repository: pull, fetch, push, stage, discard, and the recent commits.

use gpui::{
    AnyElement, App, Context, Entity, FocusHandle, FontWeight, SharedString, Window, div, point,
    prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Sizable as _, h_flex};
use sage_domain::file_operations::GitFileMutationAction;
use sage_domain::repository::RootRepositoryStatus;
use sage_domain::resource::ResourceRef;

use crate::popover::{closing, popover_surface, render_anchored_popover};
use crate::theme::SagePalette;

use super::git_rules::{
    Transport, can_change_last_commit, current_local_branch, has_conflicts, is_safe_discard,
    partition_root_changes, push_remote, visible_remotes,
};
use super::rail::EditorRail;
use super::rail_git::GitRailState;
use super::rail_git_questions::Question;
use crate::ui::{ContextMenu, ContextMenuItem, KeyboardStop as _, copy_and_toast, with_menu_keys};

pub(super) const MORE_MENU: &str = "scm-more-menu";
const MORE_MENU_WIDTH: f32 = 240.0;

pub(super) fn render_more_menu(
    git: &GitRailState,
    root: &RootRepositoryStatus,
    p: SagePalette,
    window: &mut Window,
    cx: &mut Context<EditorRail>,
) -> Option<AnyElement> {
    let commit_box = git.commit_boxes.get(&root.root_id)?;
    let bounds = commit_box.more_button_bounds.get()?;
    let is_free = !git.busy;
    let can_remote = is_free && !root.truncated && !has_conflicts(root);
    let can_push = can_remote && current_local_branch(root.branch.as_deref()).is_some();
    let rail = cx.entity();
    let rid = &root.root_id;

    let root_id = rid.clone();
    let can_pull = can_remote && root.upstream.is_some();
    let mut remote_work = vec![item(
        &rail,
        "scm-m-pull",
        "Pull (Fast-Forward)",
        can_pull,
        move |rail, _, cx| rail.git.pull_root(&rail.state, root_id.clone(), cx),
    )];
    let transport = |remote: String, name: &str, can_run, transport: Transport| {
        let (id, label) = (format!("scm-{name}-{remote}"), format!("{name} {remote}"));
        let root_id = rid.clone();
        item(&rail, id, label, can_run, move |rail, _, cx| {
            let (root_id, remote) = (root_id.clone(), remote.clone());
            rail.git
                .remote_transport(&rail.state, root_id, remote, transport, cx);
        })
    };
    for remote in visible_remotes(&root.remotes) {
        remote_work.push(transport(
            remote.clone(),
            "Fetch",
            can_remote,
            Transport::Fetch,
        ));
        remote_work.push(transport(remote, "Push", can_push, Transport::Push));
    }
    if let Some(remote) = push_remote(root) {
        remote_work.push(transport(remote, "Sync", can_remote, Transport::Sync));
    }

    let parts = partition_root_changes(&root.changes);
    let stage = |label, files: &[&sage_domain::repository::FileChange], action| {
        let files: Vec<ResourceRef> = files.iter().map(|change| change.resource.clone()).collect();
        let root_id = rid.clone();
        let can_run = is_free && !files.is_empty();
        item(&rail, label, label, can_run, move |rail, _, cx| {
            let (root_id, files) = (root_id.clone(), files.clone());
            rail.git.change_all(&rail.state, root_id, files, action, cx);
        })
    };
    let root_id = rid.clone();
    let has_safe_discard = !root.truncated && root.changes.iter().any(is_safe_discard);
    let changes = vec![
        stage(
            "Stage All Changes",
            &parts.unstaged,
            GitFileMutationAction::Stage,
        ),
        stage(
            "Unstage All Changes",
            &parts.staged,
            GitFileMutationAction::Unstage,
        ),
        item(
            &rail,
            "scm-m-discall",
            "Discard All Changes…",
            is_free && has_safe_discard,
            move |rail, _, cx| rail.git.ask(root_id.clone(), Question::DiscardAll, cx),
        ),
    ];

    let (stash_root, pop_root) = (rid.clone(), rid.clone());
    let latest = git.stashes(rid).first().map(|stash| stash.oid.clone());
    let stashes = vec![
        item(
            &rail,
            "scm-menu-stash",
            "Stash Changes…",
            is_free && !root.changes.is_empty() && !has_conflicts(root),
            move |rail, window, cx| rail.git.ask_to_stash(stash_root.clone(), window, cx),
        ),
        item(
            &rail,
            "scm-m-pop",
            "Pop Latest Stash",
            is_free && latest.is_some(),
            move |rail, _, cx| {
                if let Some(oid) = latest.clone() {
                    rail.git
                        .restore_stash(&rail.state, pop_root.clone(), oid, false, cx);
                }
            },
        ),
    ];

    let (undo_root, commits_root) = (rid.clone(), rid.clone());
    let last = root.recent_commits.first().map(|last| last.sha.clone());
    let commits = vec![
        item(
            &rail,
            "scm-undo-commit",
            "Undo Last Commit",
            is_free && last.is_some() && can_change_last_commit(root),
            move |rail, _, cx| {
                if let Some(sha) = last.clone() {
                    rail.git
                        .undo_last_commit(&rail.state, undo_root.clone(), sha, cx);
                }
            },
        ),
        item(
            &rail,
            "scm-m-commits",
            format!("Recent Commits ({})", root.recent_commits.len()),
            true,
            move |rail, window, cx| {
                rail.git.recent_commits_root = Some(commits_root.clone());
                rail.git.focus_before_commits = window.focused(cx);
                window.focus(&rail.git.commits_focus, cx);
                cx.notify();
            },
        ),
    ];

    let menu = ContextMenu::new(
        MORE_MENU,
        point(bounds.right() - px(MORE_MENU_WIDTH), bounds.bottom()).into(),
        vec![remote_work, changes, stashes, commits],
    )
    .width(MORE_MENU_WIDTH);
    let close = closing(&rail, |rail| rail.git.more_menu_root.take().is_some());
    Some(menu.render(p, window, close, cx))
}

fn item(
    rail: &Entity<EditorRail>,
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    can_run: bool,
    run: impl Fn(&mut EditorRail, &mut Window, &mut Context<EditorRail>) + 'static,
) -> ContextMenuItem {
    let rail = rail.clone();
    let run = move |window: &mut Window, cx: &mut App| {
        rail.update(cx, |rail, cx| run(rail, window, cx));
    };
    ContextMenuItem::new(id, label, run).only_if(can_run)
}

pub(super) fn render_recent_commits(
    focus: &FocusHandle,
    root: &RootRepositoryStatus,
    p: SagePalette,
    cx: &mut Context<EditorRail>,
) -> AnyElement {
    let back_root = root.root_id.clone();
    let mut panel = popover_surface(&p)
        .w(px(MORE_MENU_WIDTH))
        .p_2()
        .gap_1()
        .child(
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
                        .debug_selector(|| "scm-commits-back".into())
                        .xsmall()
                        .ghost()
                        .label("Back")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.git.recent_commits_root = None;
                            this.git.more_menu_root = Some(back_root.clone());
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
                    .debug_selector(move || format!("scm-rc-{idx}"))
                    .px_1p5()
                    .py_0p5()
                    .gap_1p5()
                    .rounded(px(5.0))
                    .cursor_pointer()
                    .hover(move |s| s.bg(p.row_hover))
                    .menu_stop(c.subject.clone(), &p)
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
    render_anchored_popover(
        MORE_MENU,
        div().absolute().top_full().right_0().mt(px(4.0)),
        with_menu_keys(panel, focus).into_any_element(),
        closing(&cx.entity(), |rail| {
            rail.git.recent_commits_root.take().is_some()
        }),
        cx,
    )
}

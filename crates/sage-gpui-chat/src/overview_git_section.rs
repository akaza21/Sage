//! Renders Overview's Source Control section: interactive repo/branch rows with
//! tabular `+X −Y` stats, expandable changed files opening Editor with Back-to-chat,
//! and Associated PR rows with rich hover cards.

use std::collections::HashSet;

use gpui::{
    App, Div, Entity, FontWeight, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Role, SharedString, StatefulInteractiveElement as _, Styled as _, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::tooltip::Tooltip;
use gpui_component::{h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_core::text::counted;

use super::overview_parts::{count_pill, link_row};
use super::overview_pr_card::{build_repo_tooltip, render_pull_request};
use sage_gpui_core::loading::loading_line;
use sage_gpui_core::shell_shared::overview_git_model::{
    OverviewChangedFile, OverviewGitModel, OverviewRepoLine, UnlistedPullRequests,
};
use sage_gpui_core::state::{EditorRailTab, WorkbenchState};
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::ui::{
    KeyboardStop as _, Labeled as _, change_counts, fold_icon, ghost_icon_button,
    marked_icon_button, picks, tinted_icon, words,
};

const ALL_PULL_REQUESTS: &str = "all-pull-requests";

fn render_changed_file(
    state: &Entity<WorkbenchState>,
    pid: Option<&str>,
    is_child: bool,
    ri: usize,
    fi: usize,
    file: &OverviewChangedFile,
    p: SagePalette,
) -> impl IntoElement + use<> {
    let (dir, name) = file
        .display_path
        .rsplit_once('/')
        .unwrap_or(("", &file.display_path));
    let group: SharedString = format!("ov-git-fg-{ri}-{fi}").into();
    let (res_diff, res_edit, pid) = (
        file.resource.clone(),
        file.resource.clone(),
        pid.map(str::to_owned),
    );
    let edit_btn = (!file.is_deleted).then(|| {
        marked_icon_button(
            SharedString::from(format!("ov-git-edit-{ri}-{fi}")),
            tinted_icon(AssetIcon::Pencil, 11.0, p.text_muted),
            "Edit file",
        )
        .size(px(18.0))
        .rounded(px(4.0))
        .invisible()
        .group_hover(group.clone(), |s| s.visible())
        .hover(move |s| s.bg(p.row_selected))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(picks(state, move |s, _, cx| {
            cx.stop_propagation();
            s.open_file_in_editor(res_edit.clone(), cx);
        }))
    });
    let can_open = !(is_child && file.is_deleted);
    let mut row = h_flex()
        .id(SharedString::from(format!("ov-git-file-{ri}-{fi}")))
        .debug_selector(move || format!("ov-git-file-{ri}-{fi}"))
        .group(group)
        .h(px(22.0))
        .px(px(4.0))
        .gap(px(5.0))
        .items_center()
        .rounded(px(6.0))
        .when(can_open, |r| {
            r.cursor_pointer()
                .hover(move |s| s.bg(p.row_hover))
                .button_stop(file.display_path.clone(), &p)
                .labeled(file.display_path.clone())
                .on_click(picks(state, move |s, _, cx| {
                    match (is_child, pid.clone()) {
                        (false, Some(pid)) => {
                            s.open_diff_in_editor_from_chat(pid, res_diff.clone(), cx)
                        }
                        _ => s.open_file_in_editor(res_diff.clone(), cx),
                    }
                }))
        })
        .when(!can_open, |r| {
            r.tooltip(|w, cx| Tooltip::new("Deleted file").build(w, cx))
        })
        .child(
            words(10.5, file.tone.color(&p), file.badge)
                .font_weight(FontWeight::SEMIBOLD)
                .w(px(11.0))
                .flex_shrink_0(),
        )
        .child(
            words(
                11.5,
                if can_open { p.text_body } else { p.text_dim },
                name.to_owned(),
            )
            .min_w_0()
            .truncate(),
        );
    row = if !dir.is_empty() {
        row.child(
            words(10.5, p.text_dim, dir.to_owned())
                .flex_1()
                .min_w_0()
                .truncate(),
        )
    } else {
        row.child(div().flex_1())
    };
    row.when(file.additions.is_some() || file.deletions.is_some(), |r| {
        r.child(
            change_counts(file.additions.unwrap_or(0), file.deletions.unwrap_or(0), &p)
                .gap(px(4.0))
                .text_size(ui_px(10.5))
                .flex_shrink_0(),
        )
    })
    .children(edit_btn)
}

fn render_repo_block(
    state: &Entity<WorkbenchState>,
    pid: Option<&str>,
    idx: usize,
    repo: &OverviewRepoLine,
    (show_folder, expanded): (bool, bool),
    p: SagePalette,
    on_toggle: impl Fn(String, &mut App) + 'static,
) -> Div {
    let (dirty, tip_repo, root_id) = (repo.changed_count > 0, repo.clone(), repo.root_id.clone());
    let interactive = dirty || !repo.is_child_repo;
    let (pill_bg, pill_fg) = if repo.is_detached {
        (p.row_hover, p.text_muted)
    } else {
        (p.accent_surface, p.accent_text)
    };
    let folder = show_folder.then(|| repo.folder.clone()).flatten().map(|f| {
        let sel = format!("ov-git-folder-{f}");
        words(11.5, p.text_primary, f)
            .debug_selector(move || sel)
            .min_w_0()
            .max_w(px(104.0))
            .truncate()
    });
    let branch_max = if folder.is_some() { 132.0 } else { 172.0 };
    let branch_pill = words(11.0, pill_fg, repo.branch.clone())
        .debug_selector(move || format!("ov-git-branch-{idx}"))
        .px(px(5.5))
        .py(px(1.0))
        .rounded(px(5.0))
        .bg(pill_bg)
        .min_w_0()
        .max_w(px(branch_max))
        .truncate();
    let ab = match (repo.ahead, repo.behind) {
        (0, 0) => None,
        (a, 0) => Some(format!("↑{a}")),
        (0, b) => Some(format!("↓{b}")),
        (a, b) => Some(format!("↑{a} ↓{b}")),
    };
    let stats = if repo.has_line_stats {
        Some(
            h_flex()
                .debug_selector(move || format!("ov-git-stats-{idx}"))
                .gap(px(2.0))
                .flex_shrink_0()
                .child(
                    change_counts(repo.additions, repo.deletions, &p)
                        .gap(px(4.0))
                        .text_size(ui_px(11.0)),
                )
                .when(repo.counts_partial, |r| {
                    r.child(words(10.5, p.text_dim, "…"))
                })
                .into_any_element(),
        )
    } else {
        repo.dirty_label.as_ref().map(|d| {
            words(11.0, p.text_muted, format!("{d} changed"))
                .flex_shrink_0()
                .into_any_element()
        })
    };
    let aria = repo
        .folder
        .as_ref()
        .map_or_else(|| repo.branch.clone(), |f| format!("{f} · {}", repo.branch));
    let row = h_flex()
        .id(SharedString::from(format!("ov-git-repo-{idx}")))
        .debug_selector(move || format!("ov-git-repo-{idx}"))
        .h(px(24.0))
        .px(px(4.0))
        .gap(px(5.0))
        .items_center()
        .rounded(px(6.0))
        .tooltip(move |w, cx| build_repo_tooltip(tip_repo.clone(), p, w, cx))
        .when(interactive, |r| {
            let state = state.clone();
            r.cursor_pointer()
                .hover(move |r| r.bg(p.row_hover))
                .button_stop(aria.clone(), &p)
                .when(dirty, |r| r.aria_expanded(expanded))
                .on_click(move |_, _, cx| {
                    if dirty {
                        on_toggle(root_id.clone(), cx);
                    } else {
                        state.update(cx, |s, cx| {
                            s.open_source_control_in_editor_from_chat(EditorRailTab::Git, cx);
                        });
                    }
                })
        })
        .when(dirty, |r| {
            r.child(tinted_icon(fold_icon(expanded), 11.0, p.text_muted).flex_shrink_0())
        })
        .children(folder)
        .child(branch_pill)
        .child(div().flex_1().min_w(px(2.0)))
        .children(ab.map(|t| words(10.5, p.text_muted, t).flex_shrink_0()))
        .children(stats);
    let files =
        (expanded && dirty).then(|| {
            let more = (repo.changed_count > repo.changes.len()).then(|| {
                if repo.is_child_repo {
                    let extra = repo.changed_count - repo.changes.len();
                    return words(11.0, p.text_dim, format!("{extra} more changed files"))
                        .px(px(6.0))
                        .py(px(2.0))
                        .into_any_element();
                }
                let total = repo
                    .dirty_label
                    .clone()
                    .unwrap_or_else(|| repo.changed_count.to_string());
                let label = format!("View all {total} in Editor");
                link_row(format!("ov-git-more-{idx}"), label.clone(), 21.0, p)
                    .px(px(6.0))
                    .on_click(picks(state, |s, _, cx| {
                        s.open_source_control_in_editor_from_chat(EditorRailTab::Git, cx)
                    }))
                    .child(words(11.0, p.accent_text, label))
                    .into_any_element()
            });
            v_flex()
                .debug_selector(move || format!("ov-git-files-{idx}"))
                .pl(px(12.0))
                .gap(px(1.0))
                .children(repo.changes.iter().enumerate().map(|(fi, f)| {
                    render_changed_file(state, pid, repo.is_child_repo, idx, fi, f, p)
                }))
                .children(more)
        });
    v_flex().gap(px(2.0)).child(row).children(files)
}

fn render_unlisted(
    idx: usize,
    prs: &UnlistedPullRequests,
    names_repo: bool,
    p: SagePalette,
) -> impl IntoElement + use<> {
    let of_repo = if names_repo {
        format!(" in {}", prs.repo)
    } else {
        String::new()
    };
    let label = format!("{} more{of_repo} on GitHub", prs.count);
    let url = prs.url.clone();
    link_row(format!("ov-pr-unlisted-{idx}"), label.clone(), 21.0, p)
        .px(px(6.0))
        .on_click(move |_, _, cx| cx.open_url(&url))
        .child(words(11.0, p.accent_text, label).min_w_0().truncate())
        .child(tinted_icon(AssetIcon::ExternalLink, 11.0, p.text_dim).flex_shrink_0())
}

pub(super) fn render_git_section(
    state: &Entity<WorkbenchState>,
    model: &OverviewGitModel,
    expanded_repos: &HashSet<String>,
    palette: SagePalette,
    on_toggle: impl Fn(String, &mut App) + Clone + 'static,
) -> Div {
    let note = |text: &String| {
        words(11.5, palette.text_dim, text.clone())
            .debug_selector(|| "ov-git-note".into())
            .flex_1()
            .min_w_0()
            .line_clamp(2)
            .text_ellipsis()
    };
    let heading = h_flex()
        .id("ov-git-header-icon")
        .debug_selector(|| "ov-git-header-icon".into())
        .size(px(18.0))
        .justify_center()
        .rounded(px(4.0))
        .role(Role::Heading)
        .aria_label("Source Control")
        .tooltip(|w, cx| Tooltip::new("Source Control").build(w, cx))
        .child(tinted_icon(AssetIcon::GitBranch, 13.5, palette.text_muted));
    let count = match model.repos.len() {
        0 => None,
        1 => Some("1 branch".to_owned()),
        n => Some(format!("{n} branches")),
    };
    let open_editor = model.has_top_level_repo.then(|| {
        ghost_icon_button(
            "ov-git-open-editor",
            AssetIcon::ExternalLink,
            "Open Source Control in Editor",
        )
        .debug_selector(|| "ov-git-open-editor".into())
        .on_click(picks(state, |s, _, cx| {
            s.open_source_control_in_editor_from_chat(EditorRailTab::Git, cx)
        }))
    });
    let multi = model.repos.len() > 1;
    let shows_all = expanded_repos.contains(ALL_PULL_REQUESTS);
    v_flex()
        .px(px(12.0))
        .py(px(7.0))
        .gap(px(4.0))
        .child(
            h_flex()
                .gap(px(6.0))
                .items_center()
                .child(heading)
                .children(count.map(|c| count_pill(c, palette)))
                .children(
                    model
                        .is_checking
                        .then(|| loading_line("ov-git-checking", "Checking Git status…", &palette)),
                )
                .children(model.scope_message.as_ref().map(note))
                .when(!model.repos.is_empty(), |h| h.child(div().flex_1()))
                .children(open_editor),
        )
        .children(model.repos.iter().enumerate().map(|(idx, repo)| {
            render_repo_block(
                state,
                model.project_id.as_deref(),
                idx,
                repo,
                (
                    multi || repo.is_child_repo,
                    expanded_repos.contains(&repo.root_id),
                ),
                palette,
                on_toggle.clone(),
            )
        }))
        .children(
            model
                .prs
                .iter()
                .chain(shows_all.then_some(&model.hidden_prs).into_iter().flatten())
                .enumerate()
                .map(|(idx, pr)| render_pull_request(state, idx, pr, palette)),
        )
        .when(!model.hidden_prs.is_empty(), |s| {
            let unlisted: usize = model.unlisted_prs.iter().map(|prs| prs.count).sum();
            let label = if shows_all {
                "Show fewer".to_owned()
            } else {
                let hidden = model.hidden_prs.len() + unlisted;
                counted(hidden, "more pull request")
            };
            s.child(
                link_row("ov-pr-more", label.clone(), 21.0, palette)
                    .px(px(6.0))
                    .aria_expanded(shows_all)
                    .on_click(move |_, _, cx| on_toggle(ALL_PULL_REQUESTS.to_owned(), cx))
                    .child(words(11.0, palette.accent_text, label)),
            )
        })
        .when(shows_all || model.hidden_prs.is_empty(), |s| {
            s.children(
                model.unlisted_prs.iter().enumerate().map(|(idx, prs)| {
                    render_unlisted(idx, prs, model.unlisted_prs.len() > 1, palette)
                }),
            )
        })
        .when(model.is_finding_prs && model.prs.is_empty(), |s| {
            s.child(loading_line(
                "ov-pr-loading",
                "Checking pull request…",
                &palette,
            ))
        })
        .children(model.forge_hint.as_ref().map(note))
}

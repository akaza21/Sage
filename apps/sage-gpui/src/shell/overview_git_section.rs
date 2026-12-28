//! Renders Overview's Source Control section: interactive repo/branch rows with
//! tabular `+X −Y` stats, expandable changed files opening Editor with Back-to-chat,
//! and Associated PR rows with rich hover cards.

use std::collections::HashSet;

use gpui::{
    AnyView, App, AppContext as _, Context, Div, Entity, FontWeight, InteractiveElement as _,
    IntoElement, MouseButton, ParentElement as _, Render, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::tooltip::Tooltip;
use gpui_component::{h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use super::overview_git_model::{OverviewChangedFile, OverviewGitModel, OverviewRepoLine};
use super::overview_parts::{count_pill, link_row};
use super::overview_pr_card::{card_asset_row, render_pull_request};
use crate::loading::loading_line;
use crate::state::{EditorRailTab, WorkbenchState};
use crate::theme::{SagePalette, ui_px};
use crate::ui::{
    KeyboardStop as _, Labeled as _, change_counts, fold_icon, ghost_icon_button,
    marked_icon_button, picks, tinted_icon, words,
};

struct RepoCard(OverviewRepoLine, SagePalette);

impl Render for RepoCard {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let (repo, p) = (&self.0, self.1);
        let ab = (repo.ahead > 0 || repo.behind > 0)
            .then(|| format!("↑{} ↓{}", repo.ahead, repo.behind));
        let branch_line = match (repo.upstream.as_deref(), ab.as_deref()) {
            (Some(u), Some(a)) => format!("{} · {u} ({a})", repo.branch),
            (Some(u), None) => format!("{} · {u}", repo.branch),
            (None, Some(a)) => format!("{} ({a})", repo.branch),
            (None, None) => repo.branch.clone(),
        };
        let hint = if repo.changed_count > 0 {
            "Click to view changed files · Open in Editor"
        } else {
            "Click to open Source Control in Editor"
        };
        let files = repo
            .dirty_label
            .clone()
            .unwrap_or_else(|| repo.changed_count.to_string());
        v_flex()
            .debug_selector(|| "ov-repo-hover-card".into())
            .w(px(268.0))
            .py(px(4.0))
            .gap(px(4.0))
            .children(repo.folder.as_ref().map(|f| {
                words(12.0, p.text_primary, f.clone())
                    .font_weight(FontWeight::MEDIUM)
                    .truncate()
            }))
            .child(card_asset_row(
                AssetIcon::GitBranch,
                p.accent_text,
                branch_line,
                p.text_secondary,
            ))
            .when(repo.changed_count > 0 || repo.dirty_label.is_some(), |c| {
                c.child(
                    h_flex()
                        .gap(px(6.0))
                        .items_center()
                        .child(words(11.5, p.text_muted, format!("{files} changed")))
                        .when(repo.has_line_stats, |r| {
                            r.child(
                                change_counts(repo.additions, repo.deletions, &p)
                                    .text_size(ui_px(11.5)),
                            )
                            .when(repo.counts_partial, |r| {
                                r.child(words(10.5, p.text_dim, "(partial)"))
                            })
                        }),
                )
            })
            .child(words(10.5, p.text_dim, hint))
    }
}

fn build_repo_tooltip(
    repo: OverviewRepoLine,
    p: SagePalette,
    w: &mut Window,
    cx: &mut App,
) -> AnyView {
    let view = cx.new(|_| RepoCard(repo, p));
    Tooltip::element(move |_, _| view.clone()).build(w, cx)
}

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
    let edit_btn = marked_icon_button(
        SharedString::from(format!("ov-git-edit-{ri}-{fi}")),
        tinted_icon(AssetIcon::Pencil, 11.0, p.text_muted),
        "Edit file",
    )
    .size(px(18.0))
    .rounded(px(4.0))
    .opacity(0.0)
    .group_hover(group.clone(), |s| s.opacity(1.0))
    .hover(move |s| s.bg(p.row_selected))
    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
    .on_click(picks(state, move |s, _, cx| {
        cx.stop_propagation();
        s.open_file_in_editor(res_edit.clone(), cx);
    }));
    link_row(
        format!("ov-git-file-{ri}-{fi}"),
        file.display_path.clone(),
        22.0,
        p,
    )
    .group(group)
    .labeled(file.display_path.clone())
    .px(px(4.0))
    .gap(px(5.0))
    .on_click(picks(state, move |s, _, cx| {
        match (is_child, pid.clone()) {
            (false, Some(pid)) => s.open_diff_in_editor_from_chat(pid, res_diff.clone(), cx),
            _ => s.open_file_in_editor(res_diff.clone(), cx),
        }
    }))
    .child(
        words(10.5, file.tone.color(&p), file.badge)
            .font_weight(FontWeight::SEMIBOLD)
            .w(px(11.0))
            .flex_shrink_0(),
    )
    .child(
        words(11.5, p.text_body, name.to_owned())
            .min_w_0()
            .truncate(),
    )
    .when(!dir.is_empty(), |r| {
        r.child(
            words(10.5, p.text_dim, dir.to_owned())
                .flex_1()
                .min_w_0()
                .truncate(),
        )
    })
    .when(dir.is_empty(), |r| r.child(div().flex_1()))
    .when(file.additions.is_some() || file.deletions.is_some(), |r| {
        r.child(
            change_counts(file.additions.unwrap_or(0), file.deletions.unwrap_or(0), &p)
                .gap(px(4.0))
                .text_size(ui_px(10.5))
                .flex_shrink_0(),
        )
    })
    .child(edit_btn)
}

fn render_repo_block(
    state: &Entity<WorkbenchState>,
    pid: Option<&str>,
    idx: usize,
    repo: &OverviewRepoLine,
    expanded: bool,
    p: SagePalette,
    on_toggle: impl Fn(String, &mut App) + 'static,
) -> Div {
    let (dirty, tip_repo, root_id) = (repo.changed_count > 0, repo.clone(), repo.root_id.clone());
    let (pill_bg, pill_fg) = if repo.is_detached {
        (p.row_hover, p.text_muted)
    } else {
        (p.accent_surface, p.accent_text)
    };
    let folder = repo.folder.clone().map(|f| {
        let sel = format!("ov-git-folder-{f}");
        words(11.5, p.text_primary, f)
            .debug_selector(move || sel)
            .min_w_0()
            .max_w(px(108.0))
            .truncate()
    });
    let branch_pill = words(11.0, pill_fg, repo.branch.clone())
        .debug_selector(move || format!("ov-git-branch-{idx}"))
        .px(px(5.5))
        .py(px(1.0))
        .rounded(px(5.0))
        .bg(pill_bg)
        .min_w_0()
        .max_w(px(136.0))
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
        .cursor_pointer()
        .hover(move |r| r.bg(p.row_hover))
        .button_stop(aria, &p)
        .when(dirty, |r| r.aria_expanded(expanded))
        .tooltip(move |w, cx| build_repo_tooltip(tip_repo.clone(), p, w, cx))
        .on_click({
            let state = state.clone();
            move |_, _, cx| {
                if dirty {
                    on_toggle(root_id.clone(), cx);
                } else {
                    state.update(cx, |s, cx| {
                        s.open_source_control_in_editor_from_chat(EditorRailTab::Git, None, cx);
                    });
                }
            }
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
        (expanded && !repo.changes.is_empty()).then(|| {
            let more = (repo.changed_count > repo.changes.len()).then(|| {
                let total = repo
                    .dirty_label
                    .clone()
                    .unwrap_or_else(|| repo.changed_count.to_string());
                let label = format!("View all {total} in Editor");
                link_row(format!("ov-git-more-{idx}"), label.clone(), 21.0, p)
                    .px(px(6.0))
                    .on_click(picks(state, |s, _, cx| {
                        s.open_source_control_in_editor_from_chat(EditorRailTab::Git, None, cx)
                    }))
                    .child(words(11.0, p.accent_text, label))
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
    let open_editor = (!model.repos.is_empty()).then(|| {
        ghost_icon_button(
            "ov-git-open-editor",
            AssetIcon::ExternalLink,
            "Open Source Control in Editor",
        )
        .debug_selector(|| "ov-git-open-editor".into())
        .on_click(picks(state, |s, _, cx| {
            s.open_source_control_in_editor_from_chat(EditorRailTab::Git, None, cx)
        }))
    });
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
                expanded_repos.contains(&repo.root_id),
                palette,
                on_toggle.clone(),
            )
        }))
        .children(
            model
                .prs
                .iter()
                .enumerate()
                .map(|(idx, pr)| render_pull_request(state, idx, pr, palette)),
        )
        .when(model.is_finding_prs && model.prs.is_empty(), |s| {
            s.child(loading_line(
                "ov-pr-loading",
                "Checking pull request…",
                &palette,
            ))
        })
        .children(model.forge_hint.as_ref().map(note))
}

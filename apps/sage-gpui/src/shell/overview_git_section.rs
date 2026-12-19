//! Renders Overview's `Git & GitHub` section from [`OverviewGitModel`]. Open pull
//! requests and the primary branch use the blue accent; green stays reserved for
//! semantic Git additions.

use gpui::{
    Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use super::overview_git_model::{
    OverviewGitModel, OverviewRepoLine, pr_state_color, pr_state_label,
};
use super::overview_tasks::count_pill;
use crate::state::WorkbenchState;
use crate::theme::SagePalette;

fn note(text: impl Into<SharedString>, palette: SagePalette) -> impl IntoElement {
    div()
        .text_size(px(11.5))
        .text_color(palette.text_dim)
        .child(text.into())
}

/// Ahead/behind and dirty count of one repository, e.g. `↑2 ↓0 · 300+ changed`.
fn repo_stats(repo: &OverviewRepoLine) -> Option<String> {
    let mut parts = Vec::new();
    if repo.ahead > 0 || repo.behind > 0 {
        parts.push(format!("↑{} ↓{}", repo.ahead, repo.behind));
    }
    if let Some(dirty) = &repo.dirty_label {
        parts.push(format!("{dirty} changed"));
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

fn repo_line(repo: &OverviewRepoLine, palette: SagePalette) -> impl IntoElement {
    h_flex()
        .gap(px(8.0))
        .items_center()
        .text_size(px(11.0))
        .text_color(palette.text_muted)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(palette.text_body)
                .child(repo.branch.clone()),
        )
        .when_some(repo_stats(repo), |row, stats| row.child(stats))
}

pub(super) fn render_git_github_section(
    state: &Entity<WorkbenchState>,
    model: &OverviewGitModel,
    palette: SagePalette,
) -> impl IntoElement {
    let n = model.branches.len();
    let mut sec = v_flex().px(px(12.0)).py(px(7.0)).gap(px(5.0)).child(
        h_flex()
            .gap(px(7.0))
            .items_center()
            .child(
                div()
                    .text_size(px(12.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette.text_muted)
                    .child("Git & GitHub"),
            )
            .when(n > 0, |r| {
                r.child(count_pill(
                    format!("{n} {}", if n == 1 { "branch" } else { "branches" }),
                    palette,
                ))
            }),
    );
    if let Some(message) = &model.scope_message {
        sec = sec.child(note(message.clone(), palette));
    }
    if model.repos.len() > 1 {
        for repo in &model.repos {
            sec = sec.child(repo_line(repo, palette));
        }
    } else if !model.branches.is_empty() {
        let mut row = h_flex().gap(px(6.0)).flex_wrap().items_center().child(
            Icon::new(AssetIcon::GitBranch)
                .size(px(12.5))
                .text_color(palette.text_muted),
        );
        for (i, br) in model.branches.iter().enumerate() {
            row = row.child(
                div()
                    .max_w(px(200.0))
                    .truncate()
                    .px(px(6.0))
                    .py(px(1.5))
                    .rounded(px(5.0))
                    .bg(if i == 0 {
                        palette.accent_surface
                    } else {
                        palette.row_hover
                    })
                    .text_size(px(11.0))
                    .text_color(if i == 0 {
                        palette.accent_text
                    } else {
                        palette.text_muted
                    })
                    .child(br.clone()),
            );
        }
        if let Some(stats) = model.repos.first().and_then(repo_stats) {
            row = row.child(
                div()
                    .text_size(px(11.0))
                    .text_color(palette.text_muted)
                    .child(stats),
            );
        }
        sec = sec.child(row);
    }
    for (idx, pr) in model.prs.iter().enumerate() {
        let st = state.clone();
        let url = pr.url.clone();
        let hover = palette.row_hover;
        let color = pr_state_color(pr.state, &palette);
        let title = pr.title.clone().unwrap_or_else(|| pr.repo.clone());
        sec = sec.child(
            h_flex()
                .id(SharedString::from(format!("ov-pr-{idx}")))
                .debug_selector(move || format!("ov-pr-{idx}"))
                .h(px(24.0))
                .px(px(4.0))
                .gap(px(6.0))
                .items_center()
                .rounded(px(6.0))
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .on_click(move |_, _, cx| {
                    let target = url.clone();
                    st.update(cx, |s, cx| s.open_or_focus_browser_url(target, cx));
                })
                .child(
                    Icon::new(AssetIcon::GitPullRequest)
                        .size(px(12.5))
                        .text_color(color),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(palette.text_primary)
                        .child(format!("#{}", pr.number)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(11.5))
                        .text_color(palette.text_body)
                        .child(title),
                )
                .child(
                    div()
                        .flex_none()
                        .text_size(px(11.0))
                        .text_color(color)
                        .child(pr_state_label(pr.state)),
                ),
        );
    }
    if let Some(hint) = &model.forge_hint {
        sec = sec.child(note(hint.clone(), palette));
    }
    sec
}

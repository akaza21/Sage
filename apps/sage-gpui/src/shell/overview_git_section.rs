//! Renders Overview's Source Control section from [`OverviewGitModel`]. Uses Editor's
//! Source Control icon (`AssetIcon::GitBranch`) as the section header and GitHub-style semantic
//! PR state icons (green Open, purple Merged) without right-hand text pills.

use gpui::{
    Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, Role,
    StatefulInteractiveElement as _, Styled as _, div, px, relative,
};
use gpui_component::tooltip::Tooltip;
use gpui_component::{h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_workbench_store::PullRequestRecord;

use super::overview_git_model::{OverviewGitModel, OverviewRepoLine, pr_state_look};
use super::overview_parts::{count_pill, link_row, row_label};
use crate::loading::loading_line;
use crate::state::WorkbenchState;
use crate::theme::{SagePalette, ui_px};
use crate::ui::{Labeled as _, picks, tinted_icon, words};

/// Ahead/behind and dirty count of one repository, e.g. `↑2 ↓0 · 300+ changed`.
fn repo_stats(repo: &OverviewRepoLine) -> Option<String> {
    let moved =
        (repo.ahead > 0 || repo.behind > 0).then(|| format!("↑{} ↓{}", repo.ahead, repo.behind));
    let dirty = (repo.dirty_label.as_ref()).map(|dirty| format!("{dirty} changed"));
    let parts: Vec<_> = moved.into_iter().chain(dirty).collect();
    (!parts.is_empty()).then(|| parts.join(" · "))
}

fn render_pull_request(
    state: &Entity<WorkbenchState>,
    idx: usize,
    pr: &PullRequestRecord,
    palette: SagePalette,
) -> impl IntoElement + use<> {
    let (url, number) = (pr.url.clone(), pr.number);
    let (state_label, icon, color) = pr_state_look(pr.state, &palette);
    let repo = Some(pr.repo.as_str()).filter(|repo| !repo.is_empty());
    let title = (pr.title.as_deref().map(str::trim)).filter(|title| !title.is_empty());
    let name = title.or(repo).map(|name| format!("{name} · "));
    let place = title.and(repo).map(|repo| format!(" ({repo})"));
    let tip = format!(
        "PR #{number} · {}{state_label}{}",
        name.unwrap_or_default(),
        place.unwrap_or_default()
    );
    let shown = pr.title.clone().unwrap_or_else(|| pr.repo.clone());
    link_row(format!("ov-pr-{idx}"), tip.clone(), 24.0, palette)
        .labeled(tip)
        .px(px(4.0))
        .gap(px(6.0))
        .on_click(picks(state, move |state, _, cx| {
            state.open_or_focus_browser_url(url.clone(), cx);
        }))
        .child(
            div()
                .debug_selector(move || format!("ov-pr-icon-{idx}"))
                .flex_shrink_0()
                .child(tinted_icon(icon, 13.0, color)),
        )
        .child(
            words(12.0, palette.text_primary, format!("#{number}")).font_weight(FontWeight::MEDIUM),
        )
        .child(
            row_label(shown, palette)
                .debug_selector(move || format!("ov-pr-title-{idx}"))
                .text_size(ui_px(11.5)),
        )
}

pub(super) fn render_git_section(
    state: &Entity<WorkbenchState>,
    model: &OverviewGitModel,
    palette: SagePalette,
) -> impl IntoElement + use<> {
    let note = |text: &String| {
        words(11.5, palette.text_dim, text.clone())
            .debug_selector(|| "ov-git-note".into())
            .flex_1()
            .min_w_0()
            .line_clamp(2)
            .text_ellipsis()
    };
    let stats = |repo| repo_stats(repo).map(|text| words(11.0, palette.text_muted, text));
    let heading = h_flex()
        .id("ov-git-header-icon")
        .debug_selector(|| "ov-git-header-icon".into())
        .size(px(18.0))
        .justify_center()
        .rounded(px(4.0))
        .role(Role::Heading)
        .aria_label("Source Control")
        .tooltip(|window, cx| Tooltip::new("Source Control").build(window, cx))
        .child(tinted_icon(AssetIcon::GitBranch, 13.5, palette.text_muted));
    let count = match model.repos.len() {
        0 => None,
        1 => Some("1 branch".to_owned()),
        count => Some(format!("{count} branches")),
    };
    let section = v_flex().px(px(12.0)).py(px(7.0)).gap(px(5.0)).child(
        h_flex()
            .gap(px(6.0))
            .child(heading)
            .children(count.map(|count| count_pill(count, palette)))
            .children(
                model
                    .is_checking
                    .then(|| loading_line("ov-git-checking", "Checking Git status…", &palette)),
            )
            .children(model.scope_message.as_ref().map(note)),
    );
    let section = match model.repos.as_slice() {
        [] => section,
        [repo] => {
            let branch = words(11.0, palette.accent_text, repo.branch.clone())
                .max_w(px(200.0))
                .truncate()
                .px(px(6.0))
                .py(px(1.5))
                .rounded(px(5.0))
                .bg(palette.accent_surface);
            let row = h_flex().gap(px(6.0)).flex_wrap().child(branch);
            section.child(row.children(stats(repo)))
        }
        repos => section.children(repos.iter().map(|repo| {
            let branch = words(11.0, palette.text_muted, repo.branch.clone());
            let named = repo.folder.clone().map(|folder| {
                let selector = format!("ov-git-folder-{folder}");
                (words(11.0, palette.text_primary, folder).flex_shrink_0())
                    .debug_selector(move || selector)
                    .max_w(relative(0.5))
                    .truncate()
            });
            h_flex()
                .gap(px(8.0))
                .children(named)
                .child(branch.flex_1().min_w_0().truncate())
                .children(stats(repo))
        })),
    };
    let prs = model.prs.iter().enumerate();
    section
        .children(prs.map(|(idx, pr)| render_pull_request(state, idx, pr, palette)))
        .children(model.forge_hint.as_ref().map(note))
}

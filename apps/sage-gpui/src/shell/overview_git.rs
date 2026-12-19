//! `Artifacts`, `Referenced Threads`, and `Git & GitHub` sections for the floating `Overview` popover.

use gpui::{
    Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_domain::repository::ProjectRepositoryStatus;
use sage_workbench_store::ChatPullRequest;

use super::overview_tasks::count_pill;
use crate::state::{PendingArtifactFocus, RightPaneLens, WorkbenchState};
use crate::theme::SagePalette;

/// One Overview `Artifacts` row: a real artifact (`artifact_id`) switches the right pane to
/// that exact artifact; the trailing changed-files row (`None`) opens `Changes`.
pub(super) struct OverviewArtifactRow {
    pub label: String,
    pub artifact_id: Option<String>,
}

pub(super) fn render_artifacts_section(
    state: &Entity<WorkbenchState>,
    artifacts: &[OverviewArtifactRow],
    palette: SagePalette,
) -> impl IntoElement {
    let hover = palette.row_hover;
    let mut sec = v_flex()
        .px(px(6.0))
        .py(px(5.0))
        .gap(px(2.0))
        .border_b_1()
        .border_color(palette.hairline)
        .child(
            h_flex()
                .h(px(22.0))
                .px(px(6.0))
                .gap(px(7.0))
                .items_center()
                .child(
                    div()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.text_muted)
                        .child("Artifacts"),
                )
                .child(count_pill(artifacts.len().to_string(), palette)),
        );

    for (idx, row) in artifacts.iter().enumerate() {
        let st = state.clone();
        let target = row.artifact_id.clone();
        let icon = if target.is_none() {
            Icon::new(AssetIcon::FileDiff)
        } else {
            Icon::new(IconName::File)
        };
        sec = sec.child(
            h_flex()
                .id(SharedString::from(format!("ov-art-{idx}")))
                .debug_selector(move || format!("ov-art-{idx}"))
                .h(px(25.0))
                .px(px(8.0))
                .gap(px(8.0))
                .items_center()
                .rounded(px(6.0))
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .on_click(move |_, _, cx| {
                    st.update(cx, |s, cx| match target.clone() {
                        Some(id) => {
                            s.open_artifact_in_right_pane(Some(PendingArtifactFocus::Id(id)), cx);
                        }
                        None => s.open_right_pane_lens(RightPaneLens::Changes, cx),
                    });
                })
                .child(icon.size(px(12.5)).text_color(palette.text_muted))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(12.0))
                        .text_color(palette.text_body)
                        .child(row.label.clone()),
                ),
        );
    }
    sec
}

pub(super) fn render_referenced_threads_section(
    state: &Entity<WorkbenchState>,
    threads: &[(String, String, String)],
    palette: SagePalette,
) -> impl IntoElement {
    let hover = palette.row_hover;
    let mut sec = v_flex()
        .px(px(6.0))
        .py(px(5.0))
        .gap(px(2.0))
        .border_b_1()
        .border_color(palette.hairline)
        .child(
            h_flex()
                .h(px(22.0))
                .px(px(6.0))
                .gap(px(7.0))
                .items_center()
                .child(
                    div()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.text_muted)
                        .child("Referenced Threads"),
                )
                .child(count_pill(threads.len().to_string(), palette)),
        );

    for (idx, (pid, cid, title)) in threads.iter().enumerate() {
        let st = state.clone();
        let pid_c = pid.clone();
        let cid_c = cid.clone();
        sec = sec.child(
            h_flex()
                .id(SharedString::from(format!("ov-ref-{idx}")))
                .h(px(25.0))
                .px(px(8.0))
                .gap(px(7.0))
                .items_center()
                .rounded(px(6.0))
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .on_click(move |_, _, cx| {
                    st.update(cx, |s, cx| {
                        s.jump_to_referenced_thread(&pid_c, cid_c.clone(), cx);
                    });
                })
                .child(
                    Icon::new(AssetIcon::MessageSquare)
                        .size(px(12.5))
                        .text_color(palette.text_muted),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(12.0))
                        .text_color(palette.text_body)
                        .child(title.clone()),
                )
                .child(
                    Icon::new(IconName::ChevronRight)
                        .size(px(11.0))
                        .text_color(palette.text_dim),
                ),
        );
    }
    sec
}

pub(super) fn render_git_github_section(
    state: &Entity<WorkbenchState>,
    repositories: &ProjectRepositoryStatus,
    prs: &[ChatPullRequest],
    loading_prs: bool,
    palette: SagePalette,
) -> impl IntoElement {
    let branches: Vec<String> = repositories
        .roots
        .iter()
        .filter_map(|r| r.branch.clone())
        .collect();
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
            .when(!branches.is_empty(), |r| {
                let n = branches.len();
                r.child(count_pill(
                    format!("{n} {}", if n == 1 { "branch" } else { "branches" }),
                    palette,
                ))
            }),
    );

    if branches.is_empty() && prs.is_empty() && !loading_prs {
        return sec.child(
            div()
                .text_size(px(11.5))
                .text_color(palette.text_dim)
                .child("No repository attached to this chat."),
        );
    }

    if loading_prs {
        sec = sec.child(
            h_flex()
                .gap(px(6.0))
                .items_center()
                .child(crate::loading::render_spinner(
                    "ov-pr-loading-spinner",
                    crate::loading::SpinnerSize::Xs,
                    palette.text_muted,
                    true,
                ))
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(palette.text_muted)
                        .child("Loading pull request details…"),
                ),
        );
    }

    if !branches.is_empty() {
        let mut row = h_flex().gap(px(6.0)).flex_wrap().items_center().child(
            Icon::new(AssetIcon::GitBranch)
                .size(px(12.5))
                .text_color(palette.text_muted),
        );
        for (i, br) in branches.iter().take(4).enumerate() {
            row = row.child(
                div()
                    .max_w(px(200.0))
                    .truncate()
                    .px(px(6.0))
                    .py(px(1.5))
                    .rounded(px(5.0))
                    .bg(if i == 0 {
                        palette.row_selected
                    } else {
                        palette.row_hover
                    })
                    .text_size(px(11.0))
                    .text_color(if i == 0 {
                        palette.text_primary
                    } else {
                        palette.text_muted
                    })
                    .child(br.clone()),
            );
        }
        sec = sec.child(row);
    }

    for (idx, pr) in prs.iter().take(3).enumerate() {
        let st = state.clone();
        let url = pr.url.clone();
        let hover = palette.row_hover;
        let (state_text, state_color) = match pr.state {
            sage_workbench_store::PullRequestState::Open => ("Open", palette.success),
            sage_workbench_store::PullRequestState::Draft => ("Draft", palette.text_dim),
            sage_workbench_store::PullRequestState::Merged => ("Merged", palette.accent_text),
            sage_workbench_store::PullRequestState::Closed => ("Closed", palette.danger),
            sage_workbench_store::PullRequestState::Unknown => ("Linked", palette.text_muted),
        };
        sec = sec.child(
            h_flex()
                .id(SharedString::from(format!("ov-pr-{idx}")))
                .h(px(24.0))
                .px(px(4.0))
                .gap(px(6.0))
                .items_center()
                .rounded(px(6.0))
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .on_click(move |_, _, cx| {
                    let target = url.clone();
                    st.update(cx, |s, cx| {
                        s.open_or_focus_browser_url(target, cx);
                    });
                })
                .child(
                    Icon::new(AssetIcon::GitPullRequest)
                        .size(px(12.5))
                        .text_color(state_color),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(palette.text_primary)
                        .child(format!("PR #{}", pr.number)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(11.0))
                        .text_color(state_color)
                        .child(state_text),
                ),
        );
    }

    sec
}

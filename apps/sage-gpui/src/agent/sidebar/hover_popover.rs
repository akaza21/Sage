//! T3-Code-inspired Thread Hover Overview & Linked PR popovers shown smoothly
//! to the right of the sidebar when hovering a thread row or PR badge.

use gpui::{
    AnyElement, FontWeight, IntoElement, ParentElement as _, Styled as _, deferred, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_domain::harness::HarnessBrand;
use sage_workbench_store::{ChatPullRequest, PullRequestState};

use crate::agent::brand_color;
use crate::theme::{SagePalette, harness_brand_icon};

pub(super) struct ThreadHoverInfo<'a> {
    pub title: &'a str,
    pub status_label: &'a str,
    pub project_name: Option<&'a str>,
    pub device_name: &'a str,
    pub harness_name: Option<&'a str>,
    pub harness_brand: Option<HarnessBrand>,
    pub age: &'a str,
    pub pr: Option<&'a ChatPullRequest>,
    pub pr_focused: bool,
    pub left_anchor_px: f32,
}

pub(super) fn pr_state_style(
    state: PullRequestState,
    palette: SagePalette,
) -> (&'static str, gpui::Hsla) {
    match state {
        PullRequestState::Open => ("Open", palette.success),
        PullRequestState::Merged => ("Merged", palette.brand_antigravity),
        PullRequestState::Draft => ("Draft", palette.text_muted),
        PullRequestState::Closed => ("Closed", palette.danger),
        PullRequestState::Unknown => ("PR", palette.text_secondary),
    }
}

pub(super) fn render_thread_hover_popover(
    info: &ThreadHoverInfo<'_>,
    palette: SagePalette,
) -> AnyElement {
    let brand_tint = brand_color(info.harness_brand, &palette);
    let card = if info.pr_focused
        && let Some(pr) = info.pr
    {
        render_pr_card(pr, palette)
    } else {
        let mut body = v_flex()
            .w(px(268.0))
            .rounded(px(12.0))
            .bg(palette.popover)
            .border_1()
            .border_color(palette.hairline_strong)
            .shadow_lg()
            .p(px(11.0))
            .gap(px(6.0))
            .child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.text_primary)
                            .truncate()
                            .child(info.title.to_owned()),
                    )
                    .child(
                        div()
                            .px(px(6.0))
                            .py(px(1.5))
                            .rounded_full()
                            .bg(palette.fill_soft)
                            .text_size(px(10.0))
                            .text_color(palette.text_secondary)
                            .child(info.status_label.to_owned()),
                    ),
            )
            .child(
                h_flex()
                    .gap(px(8.0))
                    .flex_wrap()
                    .items_center()
                    .text_size(px(11.0))
                    .text_color(palette.text_muted)
                    .when_some(info.harness_name, |row, hname| {
                        row.child(
                            h_flex()
                                .gap(px(4.0))
                                .items_center()
                                .child(harness_brand_icon(info.harness_brand, 12.0, brand_tint))
                                .child(hname.to_owned()),
                        )
                    })
                    .when_some(info.project_name, |row, pname| {
                        row.child(
                            h_flex()
                                .gap(px(4.0))
                                .items_center()
                                .child(
                                    Icon::new(AssetIcon::Folder)
                                        .size(px(11.0))
                                        .text_color(palette.text_dim),
                                )
                                .child(pname.to_owned()),
                        )
                    })
                    .child(
                        h_flex()
                            .gap(px(4.0))
                            .items_center()
                            .child(
                                Icon::new(AssetIcon::Laptop)
                                    .size(px(11.0))
                                    .text_color(palette.text_dim),
                            )
                            .child(info.device_name.to_owned()),
                    )
                    .when(!info.age.is_empty(), |row| {
                        row.child(
                            div()
                                .text_color(palette.text_dim)
                                .child(info.age.to_owned()),
                        )
                    }),
            );

        if let Some(pr) = info.pr {
            let (st_lbl, st_col) = pr_state_style(pr.state, palette);
            body = body.child(
                v_flex()
                    .mt(px(2.0))
                    .pt(px(6.0))
                    .border_t_1()
                    .border_color(palette.hairline)
                    .gap(px(3.0))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(5.0))
                            .child(
                                Icon::new(AssetIcon::GitPullRequest)
                                    .size(px(12.0))
                                    .text_color(st_col),
                            )
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(palette.text_primary)
                                    .child(format!("#{}", pr.number)),
                            )
                            .child(
                                div()
                                    .px(px(5.0))
                                    .py(px(1.0))
                                    .rounded_full()
                                    .bg(palette.fill_soft)
                                    .text_size(px(10.0))
                                    .text_color(st_col)
                                    .child(st_lbl),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(11.0))
                                    .text_color(palette.text_muted)
                                    .child(pr.repo.clone()),
                            ),
                    )
                    .when_some(pr.title.as_ref(), |col, t| {
                        col.child(
                            div()
                                .text_size(px(11.5))
                                .text_color(palette.text_secondary)
                                .truncate()
                                .child(t.clone()),
                        )
                    }),
            );
        }
        body
    };

    deferred(
        div()
            .absolute()
            .top(px(84.0))
            .left(px(info.left_anchor_px))
            .child(card),
    )
    .with_priority(3)
    .into_any_element()
}

fn render_pr_card(pr: &ChatPullRequest, palette: SagePalette) -> gpui::Div {
    let (st_lbl, st_col) = pr_state_style(pr.state, palette);
    let branches = match (pr.head_ref.as_deref(), pr.base_ref.as_deref()) {
        (Some(h), Some(b)) => Some(format!("{h} → {b}")),
        (Some(h), None) => Some(h.to_owned()),
        _ => None,
    };
    v_flex()
        .w(px(284.0))
        .rounded(px(12.0))
        .bg(palette.popover)
        .border_1()
        .border_color(palette.hairline_strong)
        .shadow_lg()
        .p(px(11.0))
        .gap(px(6.0))
        .child(
            h_flex()
                .items_center()
                .gap(px(6.0))
                .child(
                    Icon::new(AssetIcon::GitPullRequest)
                        .size(px(13.0))
                        .text_color(st_col),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.text_primary)
                        .child(format!("{} #{}", pr.repo, pr.number)),
                )
                .child(div().flex_1())
                .child(
                    div()
                        .px(px(6.0))
                        .py(px(1.5))
                        .rounded_full()
                        .bg(palette.fill_soft)
                        .text_size(px(10.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(st_col)
                        .child(st_lbl),
                ),
        )
        .when_some(pr.title.as_ref(), |col, t| {
            col.child(
                div()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(palette.text_primary)
                    .whitespace_normal()
                    .child(t.clone()),
            )
        })
        .when_some(branches, |col, br| {
            col.child(
                h_flex()
                    .gap(px(4.0))
                    .items_center()
                    .text_size(px(11.0))
                    .text_color(palette.text_muted)
                    .child(
                        Icon::new(AssetIcon::GitBranch)
                            .size(px(11.0))
                            .text_color(palette.text_dim),
                    )
                    .child(div().truncate().child(br)),
            )
        })
        .when_some(pr.body_preview.as_ref(), |col, body| {
            col.child(
                div()
                    .text_size(px(11.0))
                    .text_color(palette.text_secondary)
                    .whitespace_normal()
                    .max_h(px(60.0))
                    .overflow_hidden()
                    .child(body.clone()),
            )
        })
        .when_some(pr.author.as_ref(), |col, author| {
            col.child(
                div()
                    .text_size(px(10.5))
                    .text_color(palette.text_dim)
                    .child(format!("by @{author}")),
            )
        })
}

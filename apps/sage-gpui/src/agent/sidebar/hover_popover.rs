//! T3-Code-inspired Thread Hover Overview & Linked PR popovers shown smoothly
//! to the right of the sidebar when hovering a thread row or PR badge.

use gpui::{
    AnyElement, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, Styled as _,
    deferred, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_domain::harness::HarnessBrand;
use sage_ui_model::RailSessionStatus;
use sage_workbench_store::{PullRequestRecord, PullRequestState};

use super::AgentSidebar;
use super::actions::format_relative_age;
use super::inbox_projection::resolve_chat_brand;
use super::state_ops::SidebarSnapshot;
use crate::agent::brand_color;
use crate::shell::overview_git_model::{pr_state_color, pr_state_label};
use crate::theme::{SagePalette, harness_mark_tinted};

pub(super) struct ThreadHoverInfo<'a> {
    pub title: &'a str,
    pub status_label: &'a str,
    pub project_name: Option<&'a str>,
    pub device_name: &'a str,
    pub harness_name: Option<&'a str>,
    pub harness_brand: Option<HarnessBrand>,
    pub age: &'a str,
    pub pr: Option<&'a PullRequestRecord>,
    pub pr_focused: bool,
    pub left_anchor_px: f32,
    pub top_anchor_px: f32,
}

/// Anchors a thread/PR hover card beside its hovered row (`KK1`), flipping above the row's
/// bottom edge and clamping inside the sidebar viewport so it never sticks to the top or clips.
pub(super) fn compute_hover_card_top(
    row_bounds: gpui::Bounds<gpui::Pixels>,
    container_origin_y: f32,
    viewport_h: f32,
    estimated_card_h: f32,
) -> Option<f32> {
    let row_top = f32::from(row_bounds.origin.y) - container_origin_y;
    let row_h = f32::from(row_bounds.size.height);
    let row_bottom = row_top + row_h;
    let container_h = (viewport_h - container_origin_y).max(estimated_card_h + 16.0);
    if row_h <= 0.0 || row_bottom < 0.0 || row_top > container_h {
        return None;
    }
    let margin = 8.0_f32;
    let max_top = (container_h - estimated_card_h - margin).max(margin);
    let preferred = if row_top + estimated_card_h + margin <= container_h {
        row_top
    } else {
        row_bottom - estimated_card_h
    };
    Some(preferred.clamp(margin, max_top))
}

pub(super) fn pr_state_style(
    state: PullRequestState,
    palette: SagePalette,
) -> (&'static str, gpui::Hsla) {
    (pr_state_label(state), pr_state_color(state, &palette))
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
                                .child(harness_mark_tinted(
                                    &sage_ui_model::HarnessMark::from_harness(
                                        info.harness_brand,
                                        hname,
                                        None,
                                    ),
                                    12.0,
                                    brand_tint,
                                    &palette,
                                ))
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
            .debug_selector(|| "sidebar-hover-card".into())
            .absolute()
            .top(px(info.top_anchor_px))
            .left(px(info.left_anchor_px))
            .child(card),
    )
    .with_priority(3)
    .into_any_element()
}

fn render_pr_card(pr: &PullRequestRecord, palette: SagePalette) -> gpui::Div {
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

impl AgentSidebar {
    pub(super) fn render_thread_hover_overlay(
        &self,
        snap: &SidebarSnapshot,
        viewport_h: f32,
        now_ms: i64,
    ) -> Option<AnyElement> {
        let hid = self.hovered_chat_id.as_deref()?;
        let row_bounds = self.row_bounds.get(hid).and_then(|c| c.get())?;
        let (proj, chat) = snap
            .projects
            .iter()
            .chain(snap.unscoped_chats.iter())
            .flat_map(|p| p.rail_chats.iter().map(move |c| (p, c)))
            .find(|(_, c)| c.id == hid)?;
        let vm = self.rail_statuses.get(&chat.id).copied();
        let status_label = if snap.done_ids.contains(&chat.id) {
            "Done"
        } else if vm.is_some_and(|v| v.status == RailSessionStatus::Failed) {
            "Failed"
        } else if vm.and_then(|v| v.attention).is_some() {
            "Needs input"
        } else if vm.is_some_and(|v| v.status == RailSessionStatus::Interrupted) {
            "Interrupted"
        } else if vm.is_some_and(|v| v.status == RailSessionStatus::Working) {
            "Working"
        } else {
            "Ready to review"
        };
        let h_brand = resolve_chat_brand(chat, &snap.chat_brands, &snap.harnesses);
        let h_name = h_brand
            .and_then(|b| snap.harnesses.iter().find(|h| h.brand == Some(b)))
            .map(|h| h.name.as_str());
        let age = format_relative_age(chat.updated_at, now_ms);
        let pr = snap.pull_requests.get(&chat.id).and_then(|v| v.first());
        let pr_focused = self.hovered_pr_chat_id.as_deref() == Some(chat.id.as_str());
        let container_origin_y = self
            .sidebar_origin
            .get()
            .map_or(40.0, |b| f32::from(b.origin.y));
        let est_card_h = if pr_focused && pr.is_some() {
            164.0
        } else if pr.is_some() {
            136.0
        } else {
            84.0
        };
        let top_anchor_px =
            compute_hover_card_top(row_bounds, container_origin_y, viewport_h, est_card_h)?;
        let display_title = crate::shell::display_chat_title(&chat.title);
        Some(render_thread_hover_popover(
            &ThreadHoverInfo {
                title: &display_title,
                status_label,
                project_name: (!proj.name.trim().is_empty()).then_some(proj.name.as_str()),
                device_name: &snap.device_name,
                harness_name: h_name,
                harness_brand: h_brand,
                age: &age,
                pr,
                pr_focused,
                left_anchor_px: 48.0 + snap.sidebar_width + 10.0,
                top_anchor_px,
            },
            snap.palette,
        ))
    }
}

//! Agent-owned vertical `Tasks` stepper (`circle -> line -> circle`) and quick surfaces/host
//! block for the floating `Overview` popover.

use gpui::{
    AnyElement, Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _,
    px,
};
use gpui_component::{Icon, IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_store::{PlanEntry, PlanEntryState};

use crate::state::{RightPaneLens, WorkbenchState};
use crate::theme::SagePalette;

pub(super) fn count_pill(text: impl Into<SharedString>, palette: SagePalette) -> impl IntoElement {
    div()
        .px(px(6.0))
        .h(px(18.0))
        .rounded(px(5.0))
        .bg(palette.row_hover)
        .border_1()
        .border_color(palette.hairline)
        .flex()
        .items_center()
        .text_size(px(10.5))
        .text_color(palette.text_muted)
        .child(text.into())
}

/// Renders the Claude-Desktop-style agent-owned vertical `Tasks` timeline stepper.
pub(super) fn render_tasks_stepper(steps: &[PlanEntry], palette: SagePalette) -> impl IntoElement {
    let total = steps.len();
    let active_step = steps
        .iter()
        .position(|s| s.state == PlanEntryState::InProgress)
        .map(|i| i + 1)
        .unwrap_or_else(|| {
            steps
                .iter()
                .filter(|s| s.state == PlanEntryState::Completed)
                .count()
        });

    let mut block = v_flex()
        .px(px(10.0))
        .py(px(8.0))
        .border_b_1()
        .border_color(palette.hairline)
        .child(
            h_flex()
                .gap(px(6.0))
                .mb(px(5.0))
                .items_center()
                .child(
                    Icon::new(AssetIcon::ListChecks)
                        .size(px(13.0))
                        .text_color(palette.accent),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.text_muted)
                        .child("Tasks"),
                )
                .child(count_pill(format!("{active_step} of {total}"), palette)),
        );

    for (idx, step) in steps.iter().enumerate() {
        let is_first = idx == 0;
        let is_last = idx + 1 == total;
        let top_col = match step.state {
            PlanEntryState::Completed | PlanEntryState::InProgress => palette.success,
            PlanEntryState::Failed => palette.danger,
            PlanEntryState::Pending | PlanEntryState::Skipped => palette.text_dim,
        };
        let bot_col = match (step.state, steps.get(idx + 1).map(|n| n.state)) {
            (
                PlanEntryState::Completed,
                Some(PlanEntryState::Completed | PlanEntryState::InProgress),
            )
            | (PlanEntryState::Completed, _) => palette.success,
            (PlanEntryState::Failed, _) => palette.danger,
            _ => palette.text_dim,
        };

        let node: AnyElement = match step.state {
            PlanEntryState::Completed => div()
                .size(px(13.0))
                .rounded_full()
                .bg(palette.success.opacity(0.2))
                .border_1()
                .border_color(palette.success.opacity(0.75))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    Icon::new(IconName::Check)
                        .size(px(8.5))
                        .text_color(palette.success),
                )
                .into_any_element(),
            PlanEntryState::InProgress => div()
                .size(px(13.0))
                .rounded_full()
                .bg(palette.accent.opacity(0.18))
                .border_1()
                .border_color(palette.accent)
                .flex()
                .items_center()
                .justify_center()
                .child(div().size(px(5.0)).rounded_full().bg(palette.accent))
                .into_any_element(),
            PlanEntryState::Failed => div()
                .size(px(13.0))
                .rounded_full()
                .bg(palette.danger.opacity(0.2))
                .border_1()
                .border_color(palette.danger)
                .flex()
                .items_center()
                .justify_center()
                .child(
                    Icon::new(IconName::Close)
                        .size(px(8.0))
                        .text_color(palette.danger),
                )
                .into_any_element(),
            PlanEntryState::Pending | PlanEntryState::Skipped => div()
                .size(px(13.0))
                .rounded_full()
                .bg(palette.popover)
                .border_1()
                .border_color(palette.text_dim)
                .into_any_element(),
        };

        let gutter = v_flex()
            .w(px(16.0))
            .h(px(26.0))
            .items_center()
            .flex_shrink_0()
            .child(
                div()
                    .w(px(2.0))
                    .flex_1()
                    .when(!is_first, |d| d.bg(top_col.opacity(0.55))),
            )
            .child(node)
            .child(
                div()
                    .w(px(2.0))
                    .flex_1()
                    .when(!is_last, |d| d.bg(bot_col.opacity(0.55))),
            );

        let is_active = step.state == PlanEntryState::InProgress;
        let text_col = match step.state {
            PlanEntryState::Completed => palette.text_muted,
            PlanEntryState::InProgress => palette.text_primary,
            PlanEntryState::Failed => palette.danger,
            PlanEntryState::Pending | PlanEntryState::Skipped => palette.text_body,
        };

        block = block.child(
            h_flex()
                .h(px(26.0))
                .gap(px(8.0))
                .items_center()
                .child(gutter)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(12.0))
                        .when(is_active, |d| d.font_weight(FontWeight::MEDIUM))
                        .text_color(text_col)
                        .child(step.label.as_str().to_owned()),
                )
                .when(is_active, |r| {
                    r.child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(10.5))
                            .text_color(palette.accent_text)
                            .child(format!("Step {}", idx + 1)),
                    )
                }),
        );
    }

    block
}

pub(super) fn render_surfaces_and_host(
    state: &Entity<WorkbenchState>,
    changed_count: usize,
    total_add: u64,
    total_del: u64,
    touched_files: usize,
    device_name: &str,
    palette: SagePalette,
) -> impl IntoElement {
    let hover = palette.row_hover;
    let (chg_st, files_st, term_st) = (state.clone(), state.clone(), state.clone());
    v_flex()
        .p(px(5.0))
        .gap(px(1.0))
        .border_b_1()
        .border_color(palette.hairline)
        .child(
            h_flex()
                .id("ov-surf-changes")
                .h(px(29.0))
                .px(px(8.0))
                .gap(px(8.0))
                .items_center()
                .rounded(px(7.0))
                .bg(palette.row_hover.opacity(0.6))
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .on_click(move |_, _, cx| {
                    chg_st.update(cx, |s, cx| {
                        s.dismiss_overview_for_active_turn(cx);
                        s.open_right_pane_lens(RightPaneLens::Changes, cx);
                    });
                })
                .child(
                    Icon::new(AssetIcon::FileDiff)
                        .size(px(14.0))
                        .text_color(palette.text_primary),
                )
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(palette.text_primary)
                        .child("Changes"),
                )
                .when(total_add > 0 || total_del > 0, |r| {
                    r.child(
                        h_flex()
                            .gap(px(5.0))
                            .text_size(px(11.5))
                            .child(
                                div()
                                    .text_color(palette.success)
                                    .child(format!("+{total_add}")),
                            )
                            .child(
                                div()
                                    .text_color(palette.danger)
                                    .child(format!("−{total_del}")),
                            ),
                    )
                })
                .when(total_add == 0 && total_del == 0 && changed_count > 0, |r| {
                    r.child(
                        div()
                            .text_size(px(11.0))
                            .text_color(palette.text_muted)
                            .child(format!("{changed_count} files")),
                    )
                })
                .child(div().flex_1())
                .child(
                    Icon::new(IconName::ChevronRight)
                        .size(px(12.0))
                        .text_color(palette.text_dim),
                ),
        )
        .child(
            h_flex()
                .id("ov-surf-files")
                .h(px(27.0))
                .px(px(8.0))
                .gap(px(8.0))
                .items_center()
                .rounded(px(7.0))
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .on_click(move |_, _, cx| {
                    files_st.update(cx, |s, cx| {
                        s.dismiss_overview_for_active_turn(cx);
                        s.open_right_pane_lens(RightPaneLens::NewTab, cx);
                    });
                })
                .child(
                    Icon::new(IconName::File)
                        .size(px(14.0))
                        .text_color(palette.text_muted),
                )
                .child(
                    div()
                        .flex_1()
                        .text_size(px(12.5))
                        .text_color(palette.text_body)
                        .child("Files"),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(palette.text_dim)
                        .child(if touched_files > 0 {
                            format!("{touched_files} touched")
                        } else {
                            "Open".to_owned()
                        }),
                ),
        )
        .child(
            h_flex()
                .id("ov-surf-terminal")
                .h(px(27.0))
                .px(px(8.0))
                .gap(px(8.0))
                .items_center()
                .rounded(px(7.0))
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .on_click(move |_, _, cx| {
                    term_st.update(cx, |s, cx| {
                        s.dismiss_overview_for_active_turn(cx);
                        s.terminal_open = !s.terminal_open;
                        cx.notify();
                    });
                })
                .child(
                    Icon::new(AssetIcon::Terminal)
                        .size(px(14.0))
                        .text_color(palette.text_muted),
                )
                .child(
                    div()
                        .flex_1()
                        .text_size(px(12.5))
                        .text_color(palette.text_body)
                        .child("Terminal"),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(palette.text_dim)
                        .child("Ctrl+J"),
                ),
        )
        .child(
            h_flex()
                .h(px(26.0))
                .px(px(8.0))
                .gap(px(8.0))
                .items_center()
                .child(
                    Icon::new(AssetIcon::Laptop)
                        .size(px(14.0))
                        .text_color(palette.text_muted),
                )
                .child(
                    div()
                        .text_size(px(12.5))
                        .text_color(palette.text_body)
                        .child("Host"),
                )
                .child(div().flex_1())
                .child(
                    div()
                        .max_w(px(180.0))
                        .truncate()
                        .text_size(px(11.0))
                        .text_color(palette.text_dim)
                        .child(format!("Local · {device_name}")),
                ),
        )
}

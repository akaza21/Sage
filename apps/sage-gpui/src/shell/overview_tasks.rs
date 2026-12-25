//! Agent-owned vertical `Tasks` stepper (`circle -> line -> circle`) with the gated plan
//! `Proceed` action (plans never render above the composer), and the quick surfaces block.

use gpui::{
    AnyElement, App, Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _,
    px,
};
use gpui_component::{Icon, IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_store::{PlanEntry, PlanEntryState};

use crate::shell::{ToggleTerminal, keys_of};
use crate::ui::{KeyboardStop as _, Labeled as _};

use super::overview_model::PlanProceed;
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

/// Formats the Overview `Tasks` progress pill, marking unfinished steps of a dead turn as
/// `"Stopped"` instead of active in-progress (`S-125`).
pub fn format_overview_tasks_pill(steps: &[PlanEntry], turn_ended: bool) -> String {
    let total = steps.len();
    let completed = steps
        .iter()
        .filter(|s| s.state == PlanEntryState::Completed)
        .count();
    if turn_ended {
        let had_unfinished = steps.iter().any(|s| {
            matches!(
                s.state,
                PlanEntryState::InProgress | PlanEntryState::Pending
            )
        });
        if had_unfinished {
            format!("{completed} of {total} · Stopped")
        } else {
            format!("{completed} of {total}")
        }
    } else {
        let active_step = steps
            .iter()
            .position(|s| s.state == PlanEntryState::InProgress)
            .map(|i| i + 1)
            .unwrap_or(completed);
        format!("{active_step} of {total}")
    }
}

/// Returns the Overview `Files` row label and target right-pane lens (`S-126`): changed files
/// open `RightPaneLens::Changes` (not empty Home) and report `"{n} changed"` rather than `"touched"`.
pub fn overview_files_surface_action(changed_files: usize) -> (String, RightPaneLens) {
    if changed_files > 0 {
        (format!("{changed_files} changed"), RightPaneLens::Changes)
    } else {
        ("Browse".to_owned(), RightPaneLens::Files)
    }
}

/// Renders the Claude-Desktop-style agent-owned vertical `Tasks` timeline stepper.
/// When `turn_ended` is true, any unfinished `InProgress` step is shown as stopped (`S-125`);
/// `proceed` adds the plan's `Proceed` button when the latest turn awaits continuation.
pub(super) fn render_tasks_stepper(
    state: &Entity<WorkbenchState>,
    steps: &[PlanEntry],
    turn_ended: bool,
    proceed: Option<&PlanProceed>,
    palette: SagePalette,
) -> impl IntoElement {
    let total = steps.len();
    let pill_text = format_overview_tasks_pill(steps, turn_ended);

    let mut block = v_flex()
        .px(px(10.0))
        .py(px(8.0))
        .border_b_1()
        .border_color(palette.hairline)
        .child(
            h_flex()
                .min_w_0()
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
                .child(count_pill(pill_text, palette)),
        );

    for (idx, step) in steps.iter().enumerate() {
        let is_first = idx == 0;
        let is_last = idx + 1 == total;
        let effective_state = if turn_ended && step.state == PlanEntryState::InProgress {
            PlanEntryState::Skipped
        } else {
            step.state
        };
        let node: AnyElement = match effective_state {
            PlanEntryState::Completed => div()
                .size(px(14.0))
                .rounded_full()
                .border_1()
                .border_color(palette.success.opacity(0.75))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    Icon::new(IconName::Check)
                        .size(px(9.0))
                        .text_color(palette.success),
                )
                .into_any_element(),
            PlanEntryState::InProgress => div()
                .size(px(14.0))
                .rounded_full()
                .border_1()
                .border_color(palette.accent)
                .flex()
                .items_center()
                .justify_center()
                .child(div().size(px(4.0)).rounded_full().bg(palette.accent))
                .into_any_element(),
            PlanEntryState::Failed => div()
                .size(px(14.0))
                .rounded_full()
                .border_1()
                .border_color(palette.danger.opacity(0.8))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    Icon::new(IconName::Close)
                        .size(px(8.5))
                        .text_color(palette.danger),
                )
                .into_any_element(),
            PlanEntryState::Pending | PlanEntryState::Skipped => div()
                .size(px(14.0))
                .rounded_full()
                .border_1()
                .border_color(palette.text_dim.opacity(0.6))
                .into_any_element(),
        };

        let line_col = palette.hairline_strong;
        let gutter = v_flex()
            .w(px(14.0))
            .h(px(26.0))
            .items_center()
            .flex_shrink_0()
            .child(
                div()
                    .w(px(1.0))
                    .flex_1()
                    .when(!is_first, |d| d.bg(line_col)),
            )
            .child(node)
            .child(div().w(px(1.0)).flex_1().when(!is_last, |d| d.bg(line_col)));

        let is_active = effective_state == PlanEntryState::InProgress;
        let is_stopped = turn_ended && step.state == PlanEntryState::InProgress;
        let text_col = match effective_state {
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
                        .line_height(px(16.0))
                        .when(is_active, |d| d.font_weight(FontWeight::MEDIUM))
                        .text_color(text_col)
                        .child(step.label.as_str().to_owned()),
                )
                .when(is_stopped, |r| {
                    r.child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(10.5))
                            .text_color(palette.text_dim)
                            .child("Stopped"),
                    )
                }),
        );
    }

    block.when_some(proceed, |b, go| {
        b.child(render_proceed_button(state, go, palette))
    })
}

fn render_proceed_button(
    state: &Entity<WorkbenchState>,
    go: &PlanProceed,
    palette: SagePalette,
) -> impl IntoElement {
    let (st, cid, prompt) = (state.clone(), go.chat_id.clone(), go.prompt.clone());
    let hover = palette.accent_hover;
    h_flex()
        .id("ov-plan-proceed")
        .debug_selector(|| "ov-plan-proceed".into())
        .labeled("Proceed with remaining plan steps")
        .keyboard_stop(&SagePalette {
            accent: palette.text_inverse,
            ..palette
        })
        .mt(px(6.0))
        .h(px(26.0))
        .w_full()
        .justify_center()
        .items_center()
        .rounded(px(7.0))
        .bg(palette.accent)
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .text_size(px(12.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(palette.text_inverse)
        .on_click(move |_, _, cx| {
            let (target, prompt) = (cid.clone(), prompt.clone());
            st.update(cx, |s, cx| {
                let _ = s.dispatch_prompt_to_chat(Some(target), prompt, false, cx);
            });
        })
        .child("Proceed")
}

pub(super) fn render_surfaces(
    state: &Entity<WorkbenchState>,
    changed_count: usize,
    command_count: usize,
    total_add: u64,
    total_del: u64,
    palette: SagePalette,
    cx: &App,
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
                .button_stop(format!("Changes: {changed_count}"), &palette)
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
                .when(command_count > 0, |r| {
                    r.child(
                        div()
                            .truncate()
                            .text_size(px(11.0))
                            .text_color(palette.text_muted)
                            .child(format!("{command_count} by command")),
                    )
                })
                .child(div().flex_1())
                .when(total_add > 0 || total_del > 0, |r| {
                    r.child(
                        h_flex()
                            .debug_selector(|| "ov-surf-changes-diff".into())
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
                .child(
                    Icon::new(IconName::ChevronRight)
                        .size(px(12.0))
                        .text_color(palette.text_dim),
                ),
        )
        .child(
            h_flex()
                .id("ov-surf-files")
                .button_stop("Files", &palette)
                .h(px(27.0))
                .px(px(8.0))
                .gap(px(8.0))
                .items_center()
                .rounded(px(7.0))
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .on_click(move |_, _, cx| {
                    let (_, files_target) = overview_files_surface_action(changed_count);
                    files_st.update(cx, |s, cx| {
                        s.open_right_pane_lens(files_target, cx);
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
                        .child(overview_files_surface_action(changed_count).0),
                ),
        )
        .child(
            h_flex()
                .id("ov-surf-terminal")
                .button_stop("Terminal", &palette)
                .h(px(27.0))
                .px(px(8.0))
                .gap(px(8.0))
                .items_center()
                .rounded(px(7.0))
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .on_click(move |_, _, cx| {
                    term_st.update(cx, |s, cx| {
                        s.open_terminal_surface(cx);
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
                        .child(keys_of(&ToggleTerminal, cx)),
                ),
        )
}

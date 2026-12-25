//! Agent-owned vertical `Tasks` stepper (`circle -> line -> circle`) with the gated plan
//! `Proceed` action (plans never render above the composer), and the quick surfaces block.

use gpui::{
    AnyElement, App, Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_store::{PlanEntry, PlanEntryState};

use super::overview_model::PlanProceed;
use super::overview_parts::{count_pill, link_row, row_label, section_title};
use crate::shell::{ToggleTerminal, keys_of};
use crate::state::{RightPaneLens, WorkbenchState};
use crate::theme::SagePalette;
use crate::ui::{KeyboardStop as _, Labeled as _, change_counts, picks};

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
                .child(section_title("Tasks", palette))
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
        let ring = |color, inside: Option<AnyElement>| {
            h_flex()
                .size(px(14.0))
                .rounded_full()
                .border_1()
                .border_color(color)
                .justify_center()
                .children(inside)
        };
        let icon = |icon: IconName, size: f32, color| {
            let icon = Icon::new(icon).size(px(size)).text_color(color);
            Some(icon.into_any_element())
        };
        let node = match effective_state {
            PlanEntryState::Completed => {
                let color = palette.success;
                ring(color.opacity(0.75), icon(IconName::Check, 9.0, color))
            }
            PlanEntryState::InProgress => {
                let dot = div().size(px(4.0)).rounded_full().bg(palette.accent);
                ring(palette.accent, Some(dot.into_any_element()))
            }
            PlanEntryState::Failed => {
                let color = palette.danger;
                ring(color.opacity(0.8), icon(IconName::Close, 8.5, color))
            }
            PlanEntryState::Pending | PlanEntryState::Skipped => {
                ring(palette.text_dim.opacity(0.6), None)
            }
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
                    row_label(step.label.as_str().to_owned(), palette)
                        .line_height(px(16.0))
                        .when(is_active, |d| d.font_weight(FontWeight::MEDIUM))
                        .text_color(text_col),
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
    let (chat_id, prompt) = (go.chat_id.clone(), go.prompt.clone());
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
        .on_click(picks(state, move |state, _, cx| {
            let chat_id = Some(chat_id.clone());
            let _ = state.dispatch_prompt_to_chat(chat_id, prompt.clone(), false, cx);
        }))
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
    let row = |id: &'static str, icon: Icon, name: &'static str| {
        let icon = icon.size(px(14.0)).text_color(palette.text_muted);
        let label = row_label(name, palette).text_size(px(12.5));
        link_row(id, name, 27.0, palette)
            .rounded(px(7.0))
            .child(icon)
            .child(label)
    };
    let note = |text: String, color| div().text_size(px(11.0)).text_color(color).child(text);
    let has_counts = total_add > 0 || total_del > 0;
    let changes = link_row(
        "ov-surf-changes",
        format!("Changes: {changed_count}"),
        29.0,
        palette,
    )
    .rounded(px(7.0))
    .bg(palette.row_hover.opacity(0.6))
    .on_click(picks(state, |state, _, cx| {
        state.open_right_pane_lens(RightPaneLens::Changes, cx);
    }))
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
    .when(command_count > 0, |row| {
        let by_command = format!("{command_count} by command");
        row.child(note(by_command, palette.text_muted).truncate())
    })
    .child(div().flex_1())
    .when(has_counts, |row| {
        row.child(
            change_counts(total_add, total_del, &palette)
                .debug_selector(|| "ov-surf-changes-diff".into())
                .gap(px(5.0))
                .text_size(px(11.5)),
        )
    })
    .when(!has_counts && changed_count > 0, |row| {
        row.child(note(format!("{changed_count} files"), palette.text_muted))
    })
    .child(
        Icon::new(IconName::ChevronRight)
            .size(px(12.0))
            .text_color(palette.text_dim),
    );
    let (files_label, files_lens) = overview_files_surface_action(changed_count);
    let files = row("ov-surf-files", Icon::new(IconName::File), "Files")
        .on_click(picks(state, move |state, _, cx| {
            state.open_right_pane_lens(files_lens, cx);
        }))
        .child(note(files_label, palette.text_dim));
    let terminal = row(
        "ov-surf-terminal",
        Icon::new(AssetIcon::Terminal),
        "Terminal",
    )
    .on_click(picks(state, |state, _, cx| state.open_terminal_surface(cx)))
    .child(note(keys_of(&ToggleTerminal, cx), palette.text_dim));
    v_flex()
        .p(px(5.0))
        .gap(px(1.0))
        .border_b_1()
        .border_color(palette.hairline)
        .child(changes)
        .child(files)
        .child(terminal)
}

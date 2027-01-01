//! Agent-owned vertical `Tasks` stepper (`circle -> line -> circle`) with the gated plan
//! `Proceed` action (plans never render above the composer), and the quick surfaces block.

use gpui::{
    AnyElement, App, Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_store::PlanEntryState as Step;
use sage_core::text::counted;

use super::overview_model::{OverviewModel, PlanProceed};
use super::overview_parts::{count_pill, link_row, marked_title, row_label, section};
use sage_gpui_core::shell_shared::keybindings::{ToggleTerminal, keys_of};
use sage_gpui_core::state::{RightPaneLens, WorkbenchState};
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::ui::{
    KeyboardStop as _, Labeled as _, change_counts, picks, tinted_icon, words,
};

fn progress(model: &OverviewModel) -> String {
    let steps = &model.plan_steps;
    let total = steps.len();
    let done = steps
        .iter()
        .filter(|step| step.state == Step::Completed)
        .count();
    let active = steps.iter().position(|step| step.state == Step::InProgress);
    if !model.plan_turn_ended {
        format!("{} of {total}", active.map_or(done, |at| at + 1))
    } else if active.is_some() || steps.iter().any(|step| step.state == Step::Pending) {
        format!("{done} of {total} · Stopped")
    } else {
        format!("{done} of {total}")
    }
}

/// Renders the Claude-Desktop-style agent-owned vertical `Tasks` timeline stepper.
/// A step still in progress when its turn has ended is shown as stopped (`S-125`), and
/// `Proceed` appears when the latest turn awaits continuation.
pub(super) fn render_tasks_stepper(
    state: &Entity<WorkbenchState>,
    model: &OverviewModel,
    palette: SagePalette,
) -> Option<impl IntoElement + use<>> {
    let last = model.plan_steps.len().checked_sub(1)?;
    let rows = model.plan_steps.iter().enumerate().map(|(idx, step)| {
        let is_stopped = model.plan_turn_ended && step.state == Step::InProgress;
        let shown = if is_stopped {
            Step::Skipped
        } else {
            step.state
        };
        let icon =
            |icon: IconName, size, color| Some(tinted_icon(icon, size, color).into_any_element());
        let (ring, mark, text): (_, Option<AnyElement>, _) = match shown {
            Step::Completed => (
                palette.success.opacity(0.75),
                icon(IconName::Check, 9.0, palette.success),
                palette.text_muted,
            ),
            Step::InProgress => {
                let dot = div().size(px(4.0)).rounded_full().bg(palette.accent);
                (
                    palette.accent,
                    Some(dot.into_any_element()),
                    palette.text_primary,
                )
            }
            Step::Failed => (
                palette.danger.opacity(0.8),
                icon(IconName::Close, 8.5, palette.danger),
                palette.danger,
            ),
            Step::Pending | Step::Skipped => {
                (palette.text_dim.opacity(0.6), None, palette.text_body)
            }
        };
        let line = |is_drawn| {
            let line = div().w(px(1.0)).flex_1();
            line.when(is_drawn, |line| line.bg(palette.hairline_strong))
        };
        let node = h_flex()
            .size(px(14.0))
            .rounded_full()
            .border_1()
            .border_color(ring)
            .justify_center()
            .children(mark);
        let gutter = v_flex()
            .w(px(14.0))
            .h(px(26.0))
            .items_center()
            .flex_shrink_0()
            .child(line(idx > 0))
            .child(node)
            .child(line(idx < last));
        let label = row_label(step.label.as_str().to_owned(), palette)
            .line_height(ui_px(16.0))
            .when(shown == Step::InProgress, |label| {
                label.font_weight(FontWeight::MEDIUM)
            })
            .text_color(text);
        let stopped = words(10.5, palette.text_dim, "Stopped").flex_shrink_0();
        h_flex()
            .h(px(26.0))
            .gap(px(8.0))
            .child(gutter)
            .child(label)
            .children(is_stopped.then_some(stopped))
    });
    let heading = marked_title(AssetIcon::ListChecks, "Tasks", palette)
        .min_w_0()
        .mb(px(5.0))
        .child(count_pill(progress(model), palette));
    let proceed = model.plan_proceed.as_ref();
    let steps = section(palette)
        .px(px(10.0))
        .py(px(8.0))
        .child(heading)
        .children(rows);
    Some(steps.children(proceed.map(|go| render_proceed_button(state, go, palette))))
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
        .rounded(px(7.0))
        .bg(palette.accent)
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .text_size(ui_px(12.0))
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
    model: &OverviewModel,
    palette: SagePalette,
    cx: &App,
) -> impl IntoElement + use<> {
    let row = |id: &'static str, icon: Icon, name: &'static str, note: String| {
        link_row(id, name, 27.0, palette)
            .rounded(px(7.0))
            .child(tinted_icon(icon, 14.0, palette.text_muted))
            .child(row_label(name, palette).text_size(ui_px(12.5)))
            .child(words(11.0, palette.text_dim, note))
    };
    let note = |text| words(11.0, palette.text_muted, text);
    let changed = model.changed_count;
    let (added, removed) = (model.total_add, model.total_del);
    let counts = if added > 0 || removed > 0 {
        let counts = change_counts(added, removed, &palette)
            .debug_selector(|| "ov-surf-changes-diff".into())
            .gap(px(5.0))
            .text_size(ui_px(11.5));
        Some(counts)
    } else {
        (changed > 0).then(|| note(counted(changed, "file")))
    };
    let changes = link_row(
        "ov-surf-changes",
        format!("Changes: {changed}"),
        29.0,
        palette,
    )
    .rounded(px(7.0))
    .bg(palette.row_hover.opacity(0.6))
    .on_click(picks(state, |state, _, cx| {
        state.open_right_pane_lens(RightPaneLens::Changes, cx);
    }))
    .child(tinted_icon(AssetIcon::FileDiff, 14.0, palette.text_primary))
    .child(words(12.5, palette.text_primary, "Changes").font_weight(FontWeight::MEDIUM))
    .child(div().flex_1())
    .children(counts)
    .child(tinted_icon(IconName::ChevronRight, 12.0, palette.text_dim));
    let (files_note, files_lens) = if changed > 0 {
        let by_command = match model.command_count {
            0 => String::new(),
            count => format!(", {count} by command"),
        };
        (
            format!("{changed} changed{by_command}"),
            RightPaneLens::Changes,
        )
    } else {
        ("Browse".to_owned(), RightPaneLens::Files)
    };
    let files = row(
        "ov-surf-files",
        IconName::FolderOpen.into(),
        "Files",
        files_note,
    );
    let keys = keys_of(&ToggleTerminal, cx);
    let terminal = row(
        "ov-surf-terminal",
        IconName::SquareTerminal.into(),
        "Terminal",
        keys,
    );
    section(palette)
        .p(px(5.0))
        .gap(px(1.0))
        .child(changes)
        .child(files.on_click(picks(state, move |state, _, cx| {
            state.open_right_pane_lens(files_lens, cx);
        })))
        .child(terminal.on_click(picks(state, |state, _, cx| state.open_terminal_surface(cx))))
}

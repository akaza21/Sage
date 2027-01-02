//! Shared Harnesses row helpers: default-switch scroll compensation, blue `Default agent`
//! pill, inline `Model` / `Thinking level` controls, and `Needs attention` inline review panel
//! reused by both Settings -> Harnesses and Onboarding -> Harnesses.

use gpui::{
    AnyElement, App, ClickEvent, Div, IntoElement as _, ParentElement as _, SharedString,
    Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{IconName, StyledExt as _, h_flex, v_flex};
use sage_domain::harness::{HarnessDefinition, ModelOption};

use super::rows::{buttons, muted_text};
use super::ui::{action_button, dropdown_trigger, primary_action_button, status_dot_label};
use sage_gpui_chat::agent::cap_effort;
use sage_gpui_core::loading::loading_line;
use sage_gpui_core::popover::{
    BoundsCell, PopoverAnchor, anchor_from_button_bounds, bounds_tracker,
};
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::ui::{copy_and_toast, tinted_icon, words};

/// Fallback height (in px) of the inline Model + Thinking level panel when unmeasured.
pub(super) const DEFAULT_INLINE_PANEL_HEIGHT_PX: f32 = 58.0;

/// Computes the compensated vertical scroll offset (`<= 0.0`) after promoting `next_default_idx`
/// when `prev_default_idx` was above it, preventing the clicked row and rows below it from
/// shifting upward under the user's pointer.
pub(super) fn compensated_scroll_y_after_default_switch(
    current_scroll_y: f32,
    prev_default_idx: Option<usize>,
    next_default_idx: Option<usize>,
    collapsed_panel_height: f32,
) -> f32 {
    if let (Some(prev), Some(next)) = (prev_default_idx, next_default_idx)
        && prev < next
        && collapsed_panel_height > 0.0
    {
        return (current_scroll_y + collapsed_panel_height).min(0.0);
    }
    current_scroll_y.min(0.0)
}

/// Crisp blue `Default agent` pill with check icon (strict blue accent).
pub(super) fn default_agent_pill(palette: SagePalette) -> Div {
    h_flex()
        .h(px(24.0))
        .px(px(8.0))
        .gap(px(4.0))
        .rounded(px(6.0))
        .bg(palette.accent_surface)
        .flex_shrink_0()
        .whitespace_nowrap()
        .child(tinted_icon(IconName::Check, 11.5, palette.accent))
        .child(words(11.5, palette.accent_text, "Default agent").font_medium())
}

/// Crisp 3px blue left accent bar pinned to the active default harness row.
pub(super) fn default_left_accent_bar(palette: SagePalette) -> Div {
    div()
        .absolute()
        .left_0()
        .top(px(6.0))
        .bottom(px(6.0))
        .w(px(3.0))
        .rounded_r(px(2.0))
        .bg(palette.accent)
}

/// Colored status dot + label for an `Available on this device` harness row.
pub(super) fn availability_status_dot(
    signed_in: bool,
    detecting: bool,
    palette: SagePalette,
) -> Div {
    if detecting {
        status_dot_label(palette.accent, "Checking…", palette.text_muted)
    } else if signed_in {
        status_dot_label(palette.success, "Signed in", palette.text_secondary)
    } else {
        status_dot_label(palette.success, "Ready", palette.text_secondary)
    }
}

/// Unified status dot + label for any harness readiness state (reused by Settings and Onboarding).
pub(super) fn harness_status_indicator(
    harness: &HarnessDefinition,
    card_state: super::harness_readiness::HarnessCardState,
    signed_in: bool,
    palette: SagePalette,
) -> Div {
    use super::harness_readiness::HarnessCardState;
    use sage_domain::harness::HarnessUnavailableReason;
    match card_state {
        HarnessCardState::Ready => availability_status_dot(signed_in, false, palette),
        HarnessCardState::Detecting => availability_status_dot(false, true, palette),
        HarnessCardState::NeedsSignIn => {
            status_dot_label(palette.warning, "Needs sign-in", palette.warning)
        }
        HarnessCardState::NeedsSetup => {
            let label =
                if harness.unavailable_reason == Some(HarnessUnavailableReason::VersionTooOld) {
                    "Update required"
                } else {
                    "Needs setup"
                };
            status_dot_label(palette.warning, label, palette.warning)
        }
        HarnessCardState::NotInstalled => {
            status_dot_label(palette.text_dim, "Not installed", palette.text_muted)
        }
        HarnessCardState::NotSupported => {
            status_dot_label(palette.text_dim, "Not supported yet", palette.text_muted)
        }
    }
}

/// Plain-language explanation shown inside the expandable `Review path` inline panel.
pub(super) fn build_attention_explanation(
    harness: &HarnessDefinition,
    card_state: super::harness_readiness::HarnessCardState,
    unusable_choice: Option<&String>,
) -> String {
    use super::harness_readiness::{card_status_summary, format_unavailable_reason};
    let base = harness
        .unavailable_reason
        .map(format_unavailable_reason)
        .map(str::to_owned)
        .unwrap_or_else(|| card_status_summary(harness, card_state));
    match unusable_choice {
        Some(chosen) => format!(
            "{base} The previously chosen executable ({chosen}) is missing or cannot be used."
        ),
        None => base,
    }
}

/// Inline `Model` and `Thinking level` dropdowns shown inside the active default harness row.
#[expect(clippy::too_many_arguments, reason = "UI panel builder parameters")]
pub(super) fn render_inline_default_controls(
    id_prefix: &'static str,
    models: &[ModelOption],
    loading: bool,
    configured_model_id: Option<&str>,
    configured_effort: Option<&str>,
    panel_bounds: BoundsCell,
    palette: SagePalette,
    on_open_models: impl Fn(PopoverAnchor, &mut Window, &mut App) + 'static,
    on_open_effort: impl Fn(PopoverAnchor, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let launched = ModelOption::launched(models, configured_model_id);
    let model_label = if loading && models.is_empty() {
        "Loading models…".to_owned()
    } else if let Some(model) = launched {
        model.name.clone()
    } else if let Some(saved) = configured_model_id.filter(|id| !id.is_empty()) {
        saved.to_owned()
    } else {
        "Harness default".to_owned()
    };
    let has_models = !models.is_empty();
    let effort_levels = launched
        .and_then(|m| m.effort_levels.as_ref())
        .filter(|levels| !levels.is_empty());
    let has_efforts = effort_levels.is_some();
    let effort_label = match configured_effort {
        Some(level) if !level.is_empty() => cap_effort(level),
        _ => "Default".to_owned(),
    };
    let model_bounds = BoundsCell::default();
    let effort_bounds = BoundsCell::default();
    let model_bounds_click = model_bounds.clone();
    let effort_bounds_click = effort_bounds.clone();

    let model_field = v_flex()
        .gap(px(4.0))
        .min_w(px(180.0))
        .child(muted_text(px(11.0), "Model", palette).font_medium())
        .child(if loading && models.is_empty() {
            h_flex()
                .h(px(30.0))
                .px(px(10.0))
                .rounded(px(7.0))
                .bg(palette.well())
                .border_1()
                .border_color(palette.hairline)
                .child(loading_line(
                    format!("{id_prefix}-models-spinner"),
                    "Loading models…",
                    &palette,
                ))
                .into_any_element()
        } else {
            dropdown_trigger(
                format!("{id_prefix}-default-model-dropdown"),
                "Default model",
                model_label,
                220.0,
                !has_models,
                palette,
                model_bounds,
                move |event: &ClickEvent, window, cx| {
                    let anchor = anchor_from_button_bounds(&model_bounds_click, event.position());
                    on_open_models(anchor, window, cx);
                },
            )
            .into_any_element()
        });

    let effort_field = v_flex()
        .gap(px(4.0))
        .min_w(px(140.0))
        .child(muted_text(px(11.0), "Thinking level", palette).font_medium())
        .child(dropdown_trigger(
            format!("{id_prefix}-default-effort-dropdown"),
            "Thinking level",
            effort_label,
            156.0,
            !has_efforts,
            palette,
            effort_bounds,
            move |event: &ClickEvent, window, cx| {
                let anchor = anchor_from_button_bounds(&effort_bounds_click, event.position());
                on_open_effort(anchor, window, cx);
            },
        ));

    h_flex()
        .relative()
        .w_full()
        .pl(px(30.0))
        .pt(px(4.0))
        .flex_wrap()
        .gap_x(px(12.0))
        .gap_y(px(8.0))
        .child(bounds_tracker(panel_bounds))
        .child(model_field)
        .child(effort_field)
        .into_any_element()
}

/// Expandable `Review path` inline panel for a `Needs attention` harness row.
#[expect(clippy::too_many_arguments, reason = "UI panel builder parameters")]
pub(super) fn render_needs_attention_panel(
    id_prefix: &'static str,
    harness: &HarnessDefinition,
    explanation: String,
    path_display: Option<String>,
    state: gpui::Entity<sage_gpui_core::state::WorkbenchState>,
    palette: SagePalette,
    mono: &SharedString,
    is_local: bool,
    on_choose_file: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_check_again: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let hid = &harness.id;
    let command = harness
        .update
        .as_ref()
        .map(|u| ("Update command", u.command.clone()))
        .or_else(|| {
            harness
                .install_command
                .as_ref()
                .filter(|c| !c.trim().is_empty())
                .map(|c| ("Install command", c.clone()))
        });
    let state_path = state.clone();
    let state_cmd = state;

    div()
        .w_full()
        .min_w_0()
        .pl(px(30.0))
        .pt(px(4.0))
        .child(
            v_flex()
                .w_full()
                .min_w_0()
                .p(px(12.0))
                .gap(px(10.0))
                .rounded(px(8.0))
                .bg(palette.well())
                .border_1()
                .border_color(palette.hairline_strong)
                .child(words(12.0, palette.text_secondary, explanation).line_height(ui_px(17.5)))
                .when_some(path_display, |col, path| {
                    let copied = path.clone();
                    col.child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .px(px(10.0))
                            .py(px(6.0))
                            .gap(px(8.0))
                            .rounded(px(6.0))
                            .bg(palette.card)
                            .border_1()
                            .border_color(palette.hairline)
                            .justify_between()
                            .child(
                                words(11.5, palette.text_primary, path)
                                    .font_family(mono.clone())
                                    .flex_1()
                                    .min_w_0()
                                    .truncate(),
                            )
                            .child(action_button(
                                format!("{id_prefix}-copy-path-{hid}"),
                                "Copy path",
                                IconName::Copy,
                                false,
                                palette,
                                move |_, _, cx| {
                                    copy_and_toast(
                                        &state_path,
                                        copied.clone(),
                                        "Copied binary path.",
                                        cx,
                                    );
                                },
                            )),
                    )
                })
                .when_some(command, |col, (label, cmd)| {
                    let copied = cmd.clone();
                    col.child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .px(px(10.0))
                            .py(px(6.0))
                            .gap(px(8.0))
                            .rounded(px(6.0))
                            .bg(palette.card)
                            .border_1()
                            .border_color(palette.hairline)
                            .justify_between()
                            .child(
                                h_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap(px(8.0))
                                    .child(muted_text(px(11.5), label, palette).flex_shrink_0())
                                    .child(
                                        words(11.5, palette.text_secondary, cmd)
                                            .font_family(mono.clone())
                                            .flex_1()
                                            .min_w_0()
                                            .truncate(),
                                    ),
                            )
                            .child(action_button(
                                format!("{id_prefix}-copy-cmd-{hid}"),
                                "Copy",
                                IconName::Copy,
                                false,
                                palette,
                                move |_, _, cx| {
                                    copy_and_toast(
                                        &state_cmd,
                                        copied.clone(),
                                        "Copied command.",
                                        cx,
                                    );
                                },
                            )),
                    )
                })
                .child({
                    let mut actions = Vec::with_capacity(2);
                    if is_local {
                        actions.push(
                            primary_action_button(
                                format!("{id_prefix}-choose-file-{hid}"),
                                "Choose another file…",
                                false,
                                palette,
                                on_choose_file,
                            )
                            .into_any_element(),
                        );
                    }
                    actions.push(
                        action_button(
                            format!("{id_prefix}-check-again-{hid}"),
                            "Check again",
                            IconName::RefreshCw,
                            false,
                            palette,
                            on_check_again,
                        )
                        .into_any_element(),
                    );
                    buttons(actions)
                }),
        )
        .into_any_element()
}

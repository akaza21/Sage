//! Redesigned `A · Rows` harness row for Settings -> Harnesses:
//! brand icon, name, colored status dot (`Signed in` / `Ready`), blue `Default agent` pill or
//! `Make default` (with pointer-safe scroll compensation), inline `Model` / `Thinking level`
//! dropdowns with crisp blue left accent bar, expandable `Review path` for `Needs attention`,
//! `Details >` full configuration drawer, and enable switch.

use gpui::{
    AnyElement, Context, Div, Hsla, InteractiveElement as _, IntoElement, ParentElement,
    SharedString, Stateful, StatefulInteractiveElement as _, Styled, div, prelude::FluentBuilder,
    px,
};
use gpui_component::{IconName, StyledExt as _, h_flex, v_flex};
use sage_db::provider_usage::ProviderUsageSummary;
use sage_domain::harness::HarnessDefinition;

use super::SettingsView;
use super::harness_drawer::render_harness_drawer;
use super::harness_inline::{
    build_attention_explanation, default_agent_pill, default_left_accent_bar,
    harness_status_indicator, render_inline_default_controls, render_needs_attention_panel,
};
use super::harness_readiness::{
    HarnessAuthDisplay, HarnessCardState, classify_harness_auth, classify_harness_readiness,
};
use super::popovers::SettingsPopover;
use super::rows::{copy_button, muted_text, row_title};
use super::ui::{
    action_button, card_row, chevron_button, status_badge, subtle_action_button, switch_control,
};
use sage_gpui_core::theme::{SagePalette, harness_icon, ui_px};
use sage_gpui_core::ui::{KeyboardStop as _, picks, tinted_icon};

#[expect(clippy::too_many_arguments, reason = "UI row builder parameters")]
pub(super) fn render_harness_row(
    view: &SettingsView,
    harness: &HarnessDefinition,
    is_default: bool,
    available_ids: &[String],
    provider_usage: Option<&ProviderUsageSummary>,
    palette: SagePalette,
    mono: &SharedString,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let card_state = classify_harness_readiness(harness);
    let supported = card_state != HarnessCardState::NotSupported;
    let enabled = view.ui_appearance.is_harness_enabled(&harness.id);
    let (saved_bin, saved_cfg) = view.saved_override(&harness.id);
    let configurable = (supported || saved_bin.is_some() || saved_cfg.is_some())
        && sage_acp_core::known_harness_spec(&harness.id).is_some();
    let details_open =
        configurable && view.expanded_harness_id.as_deref() == Some(harness.id.as_str());
    let needs_attention = matches!(
        card_state,
        HarnessCardState::NeedsSetup | HarnessCardState::NeedsSignIn
    );
    let review_open =
        needs_attention && view.review_path_harness_id.as_deref() == Some(harness.id.as_str());
    let auth_display = classify_harness_auth(harness, card_state, provider_usage);
    let show_signed_in = auth_display == HarnessAuthDisplay::SignedIn;
    let show_default = is_default
        && enabled
        && matches!(
            card_state,
            HarnessCardState::Ready | HarnessCardState::Detecting | HarnessCardState::NeedsSignIn
        );
    let can_set_default = sage_gpui_core::state::is_default_harness_eligible(
        harness,
        &view.ui_appearance.disabled_harnesses,
    ) && !show_default;
    let can_sign_in = auth_display == HarnessAuthDisplay::NeedsSignIn && harness.sign_in.is_some();
    let copy_install_cmd = (card_state == HarnessCardState::NotInstalled)
        .then(|| harness.install_command.clone())
        .flatten();
    let version_text = (!harness.version_checking)
        .then(|| harness.version.as_ref().map(|v| format!("v{v}")))
        .flatten();
    let update_pill = harness
        .update
        .as_ref()
        .map(|u| format!("Update {}", u.latest_version));

    let status_indicator = harness_status_indicator(harness, card_state, show_signed_in, palette);
    let hid = harness.id.clone();
    let review_hid = harness.id.clone();
    let toggle_hid = harness.id.clone();
    let set_default_hid = harness.id.clone();
    let sign_in_hid = harness.id.clone();
    let avail_for_click = available_ids.to_vec();

    let unavailable = matches!(
        card_state,
        HarnessCardState::NotInstalled | HarnessCardState::NeedsSetup
    );
    let dimmed =
        (!enabled || card_state == HarnessCardState::NotInstalled) && !details_open && !review_open;

    let inline_defaults = show_default.then(|| {
        let models = if view.harness_models_for.as_deref() == Some(harness.id.as_str()) {
            view.harness_models.as_slice()
        } else {
            &[]
        };
        let entity_models = cx.entity();
        let entity_effort = cx.entity();
        render_inline_default_controls(
            "hc",
            models,
            view.harness_models_loading,
            view.configured_default_model_id.as_deref(),
            view.configured_default_effort.as_deref(),
            view.default_harness_panel_bounds.clone(),
            palette,
            move |anchor, _, cx| {
                entity_models.update(cx, |this, cx| {
                    this.open_popover = Some((SettingsPopover::HarnessModel, anchor));
                    cx.notify();
                });
            },
            move |anchor, _, cx| {
                entity_effort.update(cx, |this, cx| {
                    this.open_popover = Some((SettingsPopover::HarnessEffort, anchor));
                    cx.notify();
                });
            },
        )
    });

    let review_panel = review_open.then(|| {
        let unusable = view
            .unusable_harness_paths
            .iter()
            .find(|p| saved_bin.as_ref() == Some(*p));
        let explanation = build_attention_explanation(harness, card_state, unusable);
        let path_display = harness.resolved_path.clone().or_else(|| saved_bin.clone());
        let choose_hid = harness.id.clone();
        render_needs_attention_panel(
            "hc",
            harness,
            explanation,
            path_display,
            view.state.clone(),
            palette,
            mono,
            view.state.read(cx).active_host_id().is_local(),
            cx.listener(move |this, _, window, cx| {
                this.choose_and_save_harness_binary(choose_hid.clone(), window, cx);
            }),
            picks(&view.state, |s, _, cx| s.recheck_harnesses(cx)),
        )
    });

    v_flex()
        .relative()
        .w_full()
        .min_w_0()
        .when(dimmed, |el| el.opacity(0.76))
        .when(show_default, |el| {
            el.bg(palette.accent_surface.opacity(0.28))
                .child(default_left_accent_bar(palette))
        })
        .child(
            card_row()
                .gap(px(8.0))
                .child(
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap_x_4()
                        .gap_y_2()
                        .child(
                            h_flex()
                                .flex_1()
                                .min_w(px(210.0))
                                .items_center()
                                .gap(px(12.0))
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .child(harness_icon(harness, 18.0, &palette)),
                                )
                                .child(
                                    h_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .flex_wrap()
                                        .items_center()
                                        .gap_x(px(8.0))
                                        .gap_y(px(2.0))
                                        .child(row_title(harness.name.clone(), palette))
                                        .when_some(version_text, |el, ver| {
                                            el.child(
                                                muted_text(px(11.5), ver, palette)
                                                    .font_family(mono.clone()),
                                            )
                                        })
                                        .child(status_indicator)
                                        .when_some(update_pill, |el, up| {
                                            el.child(status_badge(
                                                up,
                                                palette.accent_surface,
                                                palette.accent_text,
                                            ))
                                        }),
                                ),
                        )
                        .child(
                            h_flex()
                                .items_center()
                                .flex_wrap()
                                .gap(px(6.0))
                                .flex_shrink_0()
                                .max_w_full()
                                .when(show_default, |row| row.child(default_agent_pill(palette)))
                                .when(can_set_default, |row| {
                                    row.child(subtle_action_button(
                                        format!("hc-set-default-{}", harness.id),
                                        "Make default",
                                        palette,
                                        cx.listener(move |this, _, _, cx| {
                                            this.select_default_harness_preserving_scroll(
                                                set_default_hid.clone(),
                                                &avail_for_click,
                                                cx,
                                            );
                                        }),
                                    ))
                                })
                                .when(can_sign_in, |row| {
                                    row.child(action_button(
                                        format!("hc-sign-in-{}", harness.id),
                                        "Sign in",
                                        IconName::SquareTerminal,
                                        false,
                                        palette,
                                        cx.listener(move |this, _, _, cx| {
                                            this.state.update(cx, |s, cx| {
                                                s.sign_in_to_harness(sign_in_hid.clone(), cx);
                                            });
                                        }),
                                    ))
                                })
                                .when(needs_attention, |row| {
                                    row.child(chevron_button(
                                        format!("hc-review-path-{}", harness.id),
                                        if review_open {
                                            "Hide details"
                                        } else {
                                            "Review path"
                                        },
                                        review_open,
                                        palette,
                                        cx.listener(move |this, _, _, cx| {
                                            if this.review_path_harness_id.as_deref()
                                                == Some(review_hid.as_str())
                                            {
                                                this.review_path_harness_id = None;
                                            } else {
                                                this.review_path_harness_id =
                                                    Some(review_hid.clone());
                                            }
                                            cx.notify();
                                        }),
                                    ))
                                })
                                .when_some(copy_install_cmd, |row, cmd| {
                                    row.child(copy_button(
                                        format!("hc-card-install-{}", harness.id),
                                        "Copy install",
                                        cmd,
                                        "Copied install command.",
                                        palette,
                                        cx,
                                    ))
                                })
                                .when(configurable, |row| {
                                    row.child(chevron_button(
                                        format!("hc-cfg-toggle-{}", harness.id),
                                        if details_open {
                                            "Hide details"
                                        } else {
                                            "Details"
                                        },
                                        details_open,
                                        palette,
                                        cx.listener(move |this, _, window, cx| {
                                            this.toggle_harness_config(hid.clone(), window, cx);
                                        }),
                                    ))
                                })
                                .when(supported, |row| {
                                    let sw_on = !unavailable && enabled;
                                    let toggled_name = harness.name.clone();
                                    let sw = switch_control(
                                        format!("hc-enable-{}", harness.id),
                                        format!("Use {}", harness.name),
                                        sw_on,
                                        palette,
                                        cx.listener(move |this, _, _, cx| {
                                            if !unavailable {
                                                this.toggle_harness_enabled(
                                                    toggle_hid.clone(),
                                                    &toggled_name,
                                                    cx,
                                                );
                                            }
                                        }),
                                    );
                                    row.child(div().pl(px(4.0)).child(if unavailable {
                                        div().opacity(0.45).child(sw).into_any_element()
                                    } else {
                                        sw.into_any_element()
                                    }))
                                }),
                        ),
                )
                .children(inline_defaults)
                .children(review_panel),
        )
        .when(details_open, |el| {
            el.child(render_harness_drawer(
                view,
                harness,
                show_signed_in,
                palette,
                mono,
                cx,
            ))
        })
        .into_any_element()
}

pub(super) fn harness_pill(
    id: &str,
    harness: &HarnessDefinition,
    active: bool,
    hover_border: Hsla,
    palette: SagePalette,
    cx: &Context<SettingsView>,
) -> Stateful<Div> {
    let target_id = harness.id.clone();
    let id = format!("{id}-{target_id}");
    h_flex()
        .id(SharedString::from(id.clone()))
        .debug_selector(move || id)
        .h(px(28.0))
        .px(px(10.0))
        .gap(px(6.0))
        .items_center()
        .rounded(px(7.0))
        .border_1()
        .cursor_pointer()
        .when(active, |el| {
            el.bg(palette.row_selected)
                .border_color(palette.accent)
                .text_color(palette.text_primary)
                .font_medium()
        })
        .when(!active, |el| {
            el.bg(palette.well())
                .border_color(palette.hairline)
                .text_color(palette.text_secondary)
                .hover(move |s| {
                    s.bg(palette.row_hover)
                        .border_color(hover_border)
                        .text_color(palette.text_primary)
                })
        })
        .choice_stop(harness.name.clone(), active, &palette)
        .on_click(cx.listener(move |this, _, _, cx| {
            this.select_default_harness(target_id.clone(), cx);
        }))
        .child(harness_icon(harness, 14.0, &palette))
        .child(div().text_size(ui_px(12.0)).child(harness.name.clone()))
        .when(active, |el| {
            el.child(tinted_icon(IconName::Check, 11.5, palette.accent))
        })
}

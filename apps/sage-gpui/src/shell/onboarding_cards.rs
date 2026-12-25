//! Pure leaf harness readiness rows for the 3-step Setup Wizard inside a unified Linear card.

use gpui::{
    AnyElement, App, ClickEvent, Entity, Hsla, InteractiveElement as _, IntoElement,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{IconName, StyledExt as _, h_flex, v_flex};
use sage_domain::harness::{HarnessBrand, HarnessDefinition, HarnessUnavailableReason};
use sage_workbench_store::NewChatDefaults;

pub(super) use crate::settings::onboarding_ui::{
    OnboardingVoiceProbe, onboarding_pill_btn as pill_btn, render_capability_grid,
    render_voice_launch_card, render_welcome_hero,
};
use crate::settings::{HarnessCardState, card_status_summary};
use crate::state::{SettingsSection, WorkbenchState};
use crate::theme::{SagePalette, harness_mark_tinted};
use crate::ui::copy_and_toast;

pub(super) fn render_harness_row(
    harness: &HarnessDefinition,
    enabled: bool,
    is_default: bool,
    palette: SagePalette,
    mono: &SharedString,
    state: &Entity<WorkbenchState>,
    on_toggle_enable: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let dot = brand_color(harness.brand, palette);
    let hid = harness.id.clone();
    let is_ready = harness.install_state == "available";
    let is_detecting = harness.install_state == "detecting" || harness.version_checking;
    let is_not_supported =
        harness.unavailable_reason == Some(HarnessUnavailableReason::ObservationOnly);
    let is_not_installed = !is_not_supported && harness.install_state == "notInstalled";
    let needs_sign_in = is_ready
        && harness.sign_in.as_ref().is_some_and(|si| {
            si.offered_methods
                .as_ref()
                .is_some_and(|methods| !methods.is_empty())
        });
    let is_version_old = matches!(
        harness.unavailable_reason,
        Some(HarnessUnavailableReason::VersionTooOld)
    );
    let (badge, bg, fg) = if is_not_supported {
        (
            "Not supported yet",
            palette.row_selected,
            palette.text_muted,
        )
    } else if is_detecting {
        ("Checking…", palette.row_selected, palette.text_muted)
    } else if needs_sign_in {
        ("Needs sign-in", palette.row_selected, palette.warning)
    } else if is_ready {
        ("Ready", palette.diff_add_bg, palette.success)
    } else if is_not_installed {
        ("Not installed", palette.row_selected, palette.text_muted)
    } else if is_version_old {
        ("Update required", palette.danger_surface, palette.danger)
    } else {
        ("Needs setup", palette.danger_surface, palette.danger)
    };
    let subtitle = if is_not_supported {
        card_status_summary(harness, HarnessCardState::NotSupported)
    } else {
        harness
            .resolved_path
            .clone()
            .or_else(|| harness.install_command.clone())
            .unwrap_or_else(|| harness.description.clone())
    };

    h_flex()
        .w_full()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_x_3()
        .gap_y_2()
        .px(px(14.0))
        .py(px(11.0))
        .when(is_default, |el| el.bg(palette.row_selected))
        .when(!enabled, |el| el.opacity(0.62))
        .child(
            h_flex()
                .items_center()
                .gap(px(10.0))
                .flex_1()
                .min_w(px(220.0))
                .child(harness_mark_tinted(
                    &sage_ui_model::HarnessMark::from_harness(
                        harness.brand,
                        &harness.name,
                        harness.binding_id.as_deref().or(Some(harness.id.as_str())),
                    ),
                    18.0,
                    dot,
                    &palette,
                ))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(2.0))
                        .child(
                            h_flex()
                                .items_center()
                                .flex_wrap()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .text_size(px(13.0))
                                        .font_medium()
                                        .text_color(palette.text_primary)
                                        .child(harness.name.clone()),
                                )
                                .when_some(harness.version.clone(), |el, ver| {
                                    el.child(
                                        div()
                                            .text_size(px(11.5))
                                            .font_family(mono.clone())
                                            .text_color(palette.text_muted)
                                            .child(format!("v{ver}")),
                                    )
                                })
                                .child(
                                    div()
                                        .px(px(7.0))
                                        .py(px(1.5))
                                        .rounded_full()
                                        .bg(bg)
                                        .text_size(px(11.0))
                                        .font_medium()
                                        .text_color(fg)
                                        .child(badge),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(palette.text_muted)
                                .when(!is_not_supported, |el| {
                                    el.font_family(mono.clone()).truncate()
                                })
                                .child(subtitle),
                        ),
                ),
        )
        .child(
            h_flex()
                .items_center()
                .flex_wrap()
                .gap(px(6.0))
                .flex_shrink_0()
                .when(is_ready && enabled, |row| {
                    let use_id = hid.clone();
                    let st = state.clone();
                    row.child(pill_btn(
                        format!("onboard-use-{hid}"),
                        if is_default { "Default" } else { "Use" },
                        is_default.then_some(IconName::Check),
                        is_default,
                        palette,
                        move |_, _, cx| {
                            st.update(cx, |s, cx| {
                                let existing = s.runtime.settings().new_chat_defaults().ok();
                                let cached = s.cached_models_for_harness(&use_id);
                                let models = if !cached.is_empty() {
                                    cached.to_vec()
                                } else {
                                    s.runtime.known_models_for_harness(&use_id)
                                };
                                let active_model = (s.selected_harness_id.as_deref()
                                    == Some(use_id.as_str()))
                                .then(|| s.selected_model_id.clone())
                                .flatten();
                                let (model_id, effort) =
                                    crate::state::resolve_default_model_for_harness(
                                        existing.as_ref(),
                                        &use_id,
                                        &models,
                                        active_model.as_deref(),
                                    );
                                let defaults = NewChatDefaults {
                                    harness_id: Some(use_id.clone()),
                                    model_id,
                                    effort,
                                };
                                if let Err(err) = s.change_new_chat_defaults(defaults, cx) {
                                    s.push_toast(
                                        format!("Failed to save default harness: {err}"),
                                        true,
                                    );
                                }
                            });
                        },
                    ))
                })
                .when(
                    !is_not_installed && !is_version_old && harness.sign_in.is_some(),
                    |row| {
                        let sign_id = hid.clone();
                        let st = state.clone();
                        row.child(pill_btn(
                            format!("onboard-signin-{hid}"),
                            "Sign in",
                            Some(IconName::SquareTerminal),
                            false,
                            palette,
                            move |_, _, cx| {
                                st.update(cx, |s, cx| {
                                    s.complete_onboarding(cx);
                                    s.start_harness_sign_in_async(sign_id.clone(), cx);
                                });
                            },
                        ))
                    },
                )
                .when(is_not_installed, |row| {
                    let install_cmd = harness.install_command.clone();
                    let loc_st = state.clone();
                    row.when_some(install_cmd, |r, cmd| {
                        let copy_st = state.clone();
                        r.child(pill_btn(
                            format!("onboard-copy-{hid}"),
                            "Copy install",
                            Some(IconName::Copy),
                            false,
                            palette,
                            move |_, _, cx| {
                                copy_and_toast(
                                    &copy_st,
                                    cmd.clone(),
                                    "Copied install command.",
                                    cx,
                                );
                            },
                        ))
                    })
                    .child(pill_btn(
                        format!("onboard-locate-{hid}"),
                        "Locate…",
                        Some(IconName::FolderOpen),
                        false,
                        palette,
                        move |_, _, cx| {
                            loc_st.update(cx, |s, cx| {
                                s.complete_onboarding(cx);
                                s.open_settings_section(SettingsSection::Harnesses, cx);
                            });
                        },
                    ))
                })
                .when(!is_not_supported, |row| {
                    row.child(
                        div()
                            .id(SharedString::from(format!("onboard-enable-{hid}")))
                            .w(px(30.0))
                            .h(px(17.0))
                            .flex_shrink_0()
                            .rounded_full()
                            .p(px(2.5))
                            .bg(if enabled {
                                palette.accent
                            } else {
                                palette.hairline_strong
                            })
                            .flex()
                            .items_center()
                            .when(enabled, |el| el.justify_end())
                            .cursor_pointer()
                            .on_click(on_toggle_enable)
                            .child(div().size(px(12.0)).rounded_full().bg(if enabled {
                                palette.text_inverse
                            } else {
                                palette.text_secondary
                            })),
                    )
                }),
        )
        .into_any_element()
}

fn brand_color(brand: Option<HarnessBrand>, palette: SagePalette) -> Hsla {
    match brand {
        Some(HarnessBrand::Claude) => palette.brand_claude,
        Some(HarnessBrand::Codex) => palette.brand_codex,
        Some(HarnessBrand::Antigravity) => palette.brand_antigravity,
        Some(HarnessBrand::Pi) => palette.brand_pi,
        Some(HarnessBrand::OpenCode) => palette.accent,
        None => palette.text_muted,
    }
}

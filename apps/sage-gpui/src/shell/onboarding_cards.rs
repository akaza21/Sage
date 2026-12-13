//! Pure leaf harness readiness rows for the Paseo-inspired 3-step Setup Wizard.

use gpui::{
    AnyElement, App, ClickEvent, ClipboardItem, Entity, Hsla, InteractiveElement as _, IntoElement,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, IconName, StyledExt as _, h_flex, v_flex};
use sage_domain::harness::{HarnessBrand, HarnessDefinition, HarnessUnavailableReason};
use sage_workbench_store::NewChatDefaults;

pub(super) use crate::settings::onboarding_ui::{
    OnboardingVoiceProbe, onboarding_pill_btn as pill_btn, render_capability_grid,
    render_voice_launch_card, render_welcome_hero,
};
use crate::state::{SettingsSection, WorkbenchState};
use crate::theme::{SagePalette, harness_brand_icon};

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
    let is_not_installed = harness.install_state == "notInstalled";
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
    let (badge, bg, fg) = if is_detecting {
        ("Detecting…", palette.row_selected, palette.warning)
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
    let subtitle = harness
        .resolved_path
        .clone()
        .or_else(|| harness.install_command.clone())
        .unwrap_or_else(|| harness.description.clone());

    h_flex()
        .w_full()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_x_3()
        .gap_y_2()
        .px_3()
        .py_2p5()
        .rounded(px(10.0))
        .bg(palette.subcard)
        .border_1()
        .border_color(if is_default {
            palette.accent
        } else {
            palette.hairline
        })
        .when(!enabled, |el| el.opacity(0.62))
        .child(
            h_flex()
                .items_center()
                .gap_2p5()
                .flex_1()
                .min_w(px(220.0))
                .child(
                    div()
                        .id(SharedString::from(format!("onboard-enable-{hid}")))
                        .size(px(16.0))
                        .flex_shrink_0()
                        .rounded(px(4.0))
                        .border_1()
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .when(enabled, |el| {
                            el.bg(palette.accent).border_color(palette.accent).child(
                                Icon::new(IconName::Check)
                                    .size(px(11.0))
                                    .text_color(palette.text_inverse),
                            )
                        })
                        .when(!enabled, |el| {
                            el.bg(palette.composer)
                                .border_color(palette.hairline_strong)
                        })
                        .on_click(on_toggle_enable),
                )
                .child(harness_brand_icon(harness.brand, 18.0, dot))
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
                                        .text_xs()
                                        .font_semibold()
                                        .text_color(palette.text_primary)
                                        .child(harness.name.clone()),
                                )
                                .when_some(harness.version.clone(), |el, ver| {
                                    el.child(
                                        div()
                                            .text_xs()
                                            .font_family(mono.clone())
                                            .text_color(palette.text_muted)
                                            .child(format!("v{ver}")),
                                    )
                                })
                                .child(
                                    div()
                                        .px_1p5()
                                        .py(px(1.0))
                                        .rounded_full()
                                        .bg(bg)
                                        .text_xs()
                                        .text_color(fg)
                                        .child(badge),
                                ),
                        )
                        .child(
                            div()
                                .text_xs()
                                .font_family(mono.clone())
                                .text_color(palette.text_muted)
                                .truncate()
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
                                let _ =
                                    s.runtime.settings().set_new_chat_defaults(NewChatDefaults {
                                        harness_id: Some(use_id.clone()),
                                        model_id: None,
                                        effort: s.selected_effort.clone(),
                                    });
                                let chat_key = s.active_chat_key();
                                s.select_harness_for_chat(&chat_key, use_id.clone(), cx);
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
                                cx.write_to_clipboard(ClipboardItem::new_string(cmd.clone()));
                                copy_st.update(cx, |s, cx| {
                                    s.push_toast("Copied install command.", false);
                                    cx.notify();
                                });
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

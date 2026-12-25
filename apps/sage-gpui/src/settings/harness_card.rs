//! Linear multi-row `HarnessRow` inside grouped Harnesses cards: crisp `18px` brand icon,
//! muted version & path subtitle, calm `Enabled` toggle, subtle `Default` / `Sign in` /
//! `Configure >` controls, inline command strip, and expandable `Configure` drawer.

use gpui::{
    AnyElement, Context, Hsla, IntoElement, ParentElement, SharedString, Styled, div,
    prelude::FluentBuilder, px,
};
use gpui_component::{IconName, StyledExt as _, h_flex, v_flex};
use sage_acp_service::ProviderUsageSummaryDto;
use sage_domain::harness::{HarnessBinarySource, HarnessBrand, HarnessDefinition};

use super::SettingsView;
use super::harness_drawer::render_harness_drawer;
use super::harness_readiness::{
    HarnessAuthDisplay, HarnessCardState, card_status_summary, classify_harness_auth,
    classify_harness_readiness, format_unavailable_reason,
};
use super::harness_strip::{InlineStripProps, render_inline_strip};
use super::ui::{
    action_button, card_row, chevron_button, status_badge, subtle_action_button, switch_control,
};
use crate::theme::{SagePalette, harness_mark_tinted};
use crate::ui::copy_and_toast;

pub(super) fn render_harness_row(
    view: &SettingsView,
    harness: &HarnessDefinition,
    is_default: bool,
    provider_usage: Option<&ProviderUsageSummaryDto>,
    palette: SagePalette,
    mono: &SharedString,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let dot_color = brand_dot_color(harness.brand, palette);
    let configurable = sage_acp_core::known_harness_spec(&harness.id).is_some();
    let expanded = configurable && view.expanded_harness_id.as_deref() == Some(harness.id.as_str());
    let enabled = view.ui_appearance.is_harness_enabled(&harness.id);
    let saved_ov = view
        .harness_overrides
        .iter()
        .find(|ov| ov.harness_id == harness.id);
    let is_custom_bin = harness.binary_source == Some(HarnessBinarySource::Override);
    let has_custom_cfg = saved_ov.and_then(|o| o.config_dir.as_ref()).is_some();
    let card_state = classify_harness_readiness(harness);
    let unusable_choice = view
        .unusable_harness_paths
        .iter()
        .find(|path| saved_ov.is_some_and(|ov| ov.binary_path.as_ref() == Some(*path)));
    let auth_display = classify_harness_auth(harness, card_state, provider_usage);
    let show_default_badge = is_default
        && enabled
        && matches!(
            card_state,
            HarnessCardState::Ready | HarnessCardState::Detecting | HarnessCardState::NeedsSignIn
        );
    let summary = card_status_summary(harness, card_state);

    let version_text = if harness.version_checking {
        None
    } else {
        harness.version.as_ref().map(|v| format!("v{v}"))
    };
    let update_pill = harness
        .update
        .as_ref()
        .map(|u| format!("Update {}", u.latest_version));
    let display_path = harness.resolved_path.clone();

    let subtitle_text = match card_state {
        HarnessCardState::Ready => display_path.clone().unwrap_or_else(|| summary.clone()),
        _ => summary,
    };
    let subtitle_is_path = card_state == HarnessCardState::Ready && display_path.is_some();

    let (status_badge_spec, show_status_pill) = match card_state {
        HarnessCardState::Ready => ((palette.diff_add_bg, palette.success, "Ready"), false),
        HarnessCardState::Detecting => (
            (palette.row_selected, palette.text_muted, "Checking…"),
            true,
        ),
        HarnessCardState::NeedsSignIn => (
            (palette.row_selected, palette.warning, "Sign-in needed"),
            true,
        ),
        HarnessCardState::NeedsSetup => (
            (palette.danger_surface, palette.danger, "Needs setup"),
            true,
        ),
        HarnessCardState::NotInstalled => (
            (palette.row_selected, palette.text_muted, "Not installed"),
            false,
        ),
    };

    let hid = harness.id.clone();
    let toggle_hid = harness.id.clone();
    let set_default_hid = harness.id.clone();
    let sign_in_hid = harness.id.clone();
    let copy_install_cmd = (card_state == HarnessCardState::NotInstalled)
        .then(|| harness.install_command.clone())
        .flatten();
    let can_set_default = card_state == HarnessCardState::Ready && enabled && !show_default_badge;
    let show_signed_in_pill = auth_display == HarnessAuthDisplay::SignedIn;
    let can_sign_in = auth_display == HarnessAuthDisplay::NeedsSignIn && harness.sign_in.is_some();
    let inline_issue = (card_state == HarnessCardState::NeedsSetup)
        .then(|| harness.unavailable_reason.map(format_unavailable_reason))
        .flatten()
        .map(str::to_owned)
        .into_iter()
        .chain(unusable_choice.map(|chosen| {
            let instead = if harness.resolved_path.is_some() {
                "Sage uses the copy it found instead."
            } else {
                "Sage found no other copy."
            };
            format!("The program you chose is missing or cannot be used: {chosen}. {instead} Open Configure to choose again.")
        }))
        .reduce(|setup, choice| format!("{setup} {choice}"));
    let inline_signin_cmd = (card_state == HarnessCardState::NeedsSignIn)
        .then(|| harness.sign_in.as_ref().map(|s| s.command.clone()))
        .flatten()
        .filter(|c| !c.trim().is_empty());
    let inline_install_cmd = (card_state == HarnessCardState::NotInstalled)
        .then(|| harness.install_command.clone())
        .flatten()
        .filter(|c| !c.trim().is_empty());

    let has_strip = inline_issue.is_some()
        || inline_signin_cmd.is_some()
        || inline_install_cmd.is_some()
        || (card_state != HarnessCardState::Ready && display_path.is_some())
        || is_custom_bin
        || has_custom_cfg;
    let dimmed = (!enabled || card_state == HarnessCardState::NotInstalled) && !expanded;

    v_flex()
        .w_full()
        .min_w_0()
        .when(dimmed, |el| el.opacity(0.76))
        .child(
            card_row()
                .gap(px(10.0))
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
                                .min_w(px(220.0))
                                .items_center()
                                .gap(px(12.0))
                                .child(div().flex_shrink_0().child(harness_mark_tinted(
                                    &sage_ui_model::HarnessMark::from_harness(
                                        harness.brand,
                                        &harness.name,
                                        harness.binding_id.as_deref().or(Some(harness.id.as_str())),
                                    ),
                                    18.0,
                                    dot_color,
                                    &palette,
                                )))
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
                                                .when_some(version_text, |el, ver| {
                                                    el.child(
                                                        div()
                                                            .text_size(px(11.5))
                                                            .font_family(mono.clone())
                                                            .text_color(palette.text_muted)
                                                            .child(ver),
                                                    )
                                                })
                                                .when(show_default_badge, |el| {
                                                    el.child(status_badge(
                                                        "Default",
                                                        palette.accent_surface,
                                                        palette.accent_text,
                                                    ))
                                                })
                                                .when(show_signed_in_pill, |el| {
                                                    el.child(status_badge(
                                                        "Signed in",
                                                        palette.diff_add_bg,
                                                        palette.success,
                                                    ))
                                                })
                                                .when(show_status_pill, |el| {
                                                    let (bg, fg, label) = status_badge_spec;
                                                    el.child(status_badge(label, bg, fg))
                                                })
                                                .when_some(update_pill, |el, up| {
                                                    el.child(status_badge(
                                                        up,
                                                        palette.accent_surface,
                                                        palette.accent_text,
                                                    ))
                                                }),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(12.0))
                                                .line_height(px(16.5))
                                                .when(subtitle_is_path, |el| {
                                                    el.font_family(mono.clone()).truncate()
                                                })
                                                .text_color(palette.text_muted)
                                                .child(subtitle_text),
                                        ),
                                ),
                        )
                        .child(
                            h_flex()
                                .items_center()
                                .flex_wrap()
                                .gap(px(6.0))
                                .flex_shrink_0()
                                .max_w_full()
                                .when(can_set_default, |row| {
                                    row.child(subtle_action_button(
                                        format!("hc-set-default-{}", harness.id),
                                        "Make default",
                                        palette,
                                        cx.listener(move |this, _, _, cx| {
                                            this.select_default_harness(
                                                set_default_hid.clone(),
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
                                                s.start_harness_sign_in_async(
                                                    sign_in_hid.clone(),
                                                    cx,
                                                );
                                            });
                                        }),
                                    ))
                                })
                                .when_some(copy_install_cmd, |row, cmd| {
                                    row.child(action_button(
                                        format!("hc-card-install-{}", harness.id),
                                        "Copy install",
                                        IconName::Copy,
                                        false,
                                        palette,
                                        cx.listener(move |this, _, _, cx| {
                                            copy_and_toast(
                                                &this.state,
                                                cmd.clone(),
                                                "Copied install command.",
                                                cx,
                                            );
                                        }),
                                    ))
                                })
                                .when(configurable, |row| {
                                    row.child(chevron_button(
                                        format!("hc-cfg-toggle-{}", harness.id),
                                        if expanded { "Close" } else { "Configure" },
                                        expanded,
                                        palette,
                                        cx.listener(move |this, _, window, cx| {
                                            this.toggle_harness_config(hid.clone(), window, cx);
                                        }),
                                    ))
                                })
                                .child(div().pl(px(4.0)).child({
                                    // S-019 / N-014: uninstalled or NeedsSetup harnesses show toggle OFF and disabled.
                                    let unavailable = matches!(
                                        card_state,
                                        HarnessCardState::NotInstalled
                                            | HarnessCardState::NeedsSetup
                                    );
                                    let sw_on = !unavailable && enabled;
                                    let sw = switch_control(
                                        format!("hc-enable-{}", harness.id),
                                        format!("Use {}", harness.name),
                                        sw_on,
                                        palette,
                                        cx.listener(move |this, _, _, cx| {
                                            if !unavailable {
                                                this.toggle_harness_enabled(toggle_hid.clone(), cx);
                                            }
                                        }),
                                    );
                                    if unavailable {
                                        div().opacity(0.45).child(sw).into_any_element()
                                    } else {
                                        sw.into_any_element()
                                    }
                                })),
                        ),
                )
                .when(has_strip, |el| {
                    el.child(render_inline_strip(
                        harness,
                        InlineStripProps {
                            display_path: if subtitle_is_path && !is_custom_bin && !has_custom_cfg {
                                None
                            } else {
                                display_path
                            },
                            is_custom_bin,
                            has_custom_cfg,
                            inline_issue,
                            inline_signin_cmd,
                            inline_install_cmd,
                        },
                        palette,
                        mono,
                        cx,
                    ))
                }),
        )
        .when(expanded, |el| {
            el.child(render_harness_drawer(
                view,
                harness,
                show_signed_in_pill,
                palette,
                mono,
                cx,
            ))
        })
        .into_any_element()
}

pub(super) fn brand_dot_color(brand: Option<HarnessBrand>, palette: SagePalette) -> Hsla {
    match brand {
        Some(HarnessBrand::Claude) => palette.brand_claude,
        Some(HarnessBrand::Codex) => palette.brand_codex,
        Some(HarnessBrand::Antigravity) => palette.brand_antigravity,
        Some(HarnessBrand::Pi) => palette.brand_pi,
        Some(HarnessBrand::OpenCode) => palette.accent,
        None => palette.text_muted,
    }
}

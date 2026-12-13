//! Two-row `HarnessCard`: leading 20px brand icon, 4-state readiness pill with status dot,
//! per-harness Enable/Visible checkbox, inline path/sign-in/install/issue strip, and `Configure` drawer.

use gpui::{
    AnyElement, ClipboardItem, Context, Hsla, IntoElement, ParentElement, SharedString, Styled,
    div, prelude::FluentBuilder, px,
};
use gpui_component::{IconName, StyledExt as _, h_flex, v_flex};
use sage_domain::harness::{HarnessBinarySource, HarnessBrand, HarnessDefinition};

use super::SettingsView;
use super::harness_drawer::render_harness_drawer;
use super::harness_readiness::{
    HarnessCardState, card_status_summary, classify_harness_readiness, format_unavailable_reason,
};
use super::harness_strip::{InlineStripProps, render_inline_strip};
use super::ui::{action_button, checkbox_toggle, divider, status_badge, subcard};
use crate::theme::{SagePalette, harness_brand_icon};

pub(super) fn render_harness_card(
    view: &SettingsView,
    harness: &HarnessDefinition,
    is_default: bool,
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
    let is_custom_bin = harness.binary_source == Some(HarnessBinarySource::Override)
        || saved_ov.and_then(|o| o.binary_path.as_ref()).is_some();
    let has_custom_cfg = saved_ov.and_then(|o| o.config_dir.as_ref()).is_some();
    let card_state = classify_harness_readiness(harness);
    let summary = card_status_summary(harness, card_state);

    let (badge_bg, badge_fg, badge_dot, badge_label) = match card_state {
        HarnessCardState::Ready => (
            palette.diff_add_bg,
            palette.success,
            Some(palette.success),
            "Ready",
        ),
        HarnessCardState::Detecting => (
            palette.row_selected,
            palette.warning,
            Some(palette.warning),
            "Detecting",
        ),
        HarnessCardState::NeedsSignIn => (
            palette.row_selected,
            palette.warning,
            Some(palette.warning),
            "Sign-in needed",
        ),
        HarnessCardState::NeedsSetup => (
            palette.danger_surface,
            palette.danger,
            Some(palette.danger),
            "Needs setup",
        ),
        HarnessCardState::NotInstalled => (
            palette.row_selected,
            palette.text_muted,
            None,
            "Not installed",
        ),
    };
    let version_text = if harness.version_checking {
        Some("checking…".to_owned())
    } else {
        harness.version.as_ref().map(|v| format!("v{v}"))
    };
    let update_pill = harness
        .update
        .as_ref()
        .map(|u| format!("Update {}", u.latest_version));
    let display_path = harness
        .resolved_path
        .clone()
        .or_else(|| saved_ov.and_then(|o| o.binary_path.clone()));

    let hid = harness.id.clone();
    let toggle_hid = harness.id.clone();
    let set_default_hid = harness.id.clone();
    let sign_in_hid = harness.id.clone();
    let locate_hid = harness.id.clone();
    let can_set_default = card_state == HarnessCardState::Ready && enabled && !is_default;
    let can_sign_in =
        !matches!(card_state, HarnessCardState::NotInstalled) && harness.sign_in.is_some();
    let show_locate = configurable
        && matches!(
            card_state,
            HarnessCardState::NotInstalled | HarnessCardState::NeedsSetup
        );
    let copy_install_cmd = (card_state == HarnessCardState::NotInstalled)
        .then(|| harness.install_command.clone())
        .flatten();
    let inline_issue = (card_state == HarnessCardState::NeedsSetup)
        .then(|| harness.unavailable_reason.map(format_unavailable_reason))
        .flatten();
    let inline_signin_cmd = (card_state == HarnessCardState::NeedsSignIn)
        .then(|| harness.sign_in.as_ref().map(|s| s.command.clone()))
        .flatten()
        .filter(|c| !c.trim().is_empty());
    let inline_install_cmd = (card_state == HarnessCardState::NotInstalled)
        .then(|| harness.install_command.clone())
        .flatten()
        .filter(|c| !c.trim().is_empty());

    let has_strip = display_path.is_some()
        || inline_issue.is_some()
        || inline_signin_cmd.is_some()
        || inline_install_cmd.is_some()
        || has_custom_cfg;
    let dimmed = (!enabled || card_state == HarnessCardState::NotInstalled) && !expanded;

    subcard(palette)
        .gap_2p5()
        .when(dimmed, |el| el.opacity(0.74))
        .child(
            h_flex()
                .w_full()
                .flex_wrap()
                .items_start()
                .justify_between()
                .gap_x_3()
                .gap_y_2()
                .child(
                    h_flex()
                        .items_start()
                        .gap_2p5()
                        .flex_1()
                        .min_w(px(220.0))
                        .child(div().pt(px(2.0)).flex_shrink_0().child(harness_brand_icon(
                            harness.brand,
                            20.0,
                            dot_color,
                        )))
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap(px(3.0))
                                .child(
                                    h_flex()
                                        .items_center()
                                        .flex_wrap()
                                        .gap(px(6.0))
                                        .child(
                                            div()
                                                .text_sm()
                                                .font_semibold()
                                                .text_color(palette.text_primary)
                                                .child(harness.name.clone()),
                                        )
                                        .when_some(version_text, |el, ver| {
                                            el.child(
                                                div()
                                                    .text_xs()
                                                    .font_family(mono.clone())
                                                    .text_color(palette.text_muted)
                                                    .child(ver),
                                            )
                                        })
                                        .child(readiness_pill(
                                            badge_label,
                                            badge_bg,
                                            badge_fg,
                                            badge_dot,
                                        ))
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
                                        .text_xs()
                                        .line_height(px(17.0))
                                        .text_color(palette.text_secondary)
                                        .child(summary),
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
                        .child(checkbox_toggle(
                            format!("hc-enable-{}", harness.id),
                            enabled,
                            if enabled { "Enabled" } else { "Hidden" },
                            palette,
                            cx.listener(move |this, _, _, cx| {
                                this.toggle_harness_enabled(toggle_hid.clone(), cx);
                            }),
                        ))
                        .when(is_default, |el| {
                            el.child(status_badge(
                                "Default",
                                palette.accent_surface,
                                palette.accent_text,
                            ))
                        })
                        .when(can_set_default, |row| {
                            row.child(action_button(
                                format!("hc-set-default-{}", harness.id),
                                "Set default",
                                IconName::Check,
                                false,
                                palette,
                                cx.listener(move |this, _, _, cx| {
                                    this.select_default_harness(set_default_hid.clone(), cx);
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
                                        s.start_harness_sign_in_async(sign_in_hid.clone(), cx);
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
                                    cx.write_to_clipboard(ClipboardItem::new_string(cmd.clone()));
                                    this.push_pw_toast("Copied install command.", false, cx);
                                }),
                            ))
                        })
                        .when(show_locate, |row| {
                            row.child(action_button(
                                format!("hc-locate-{}", harness.id),
                                "Locate binary",
                                IconName::FolderOpen,
                                false,
                                palette,
                                cx.listener(move |this, _, window, cx| {
                                    this.locate_harness_binary(locate_hid.clone(), window, cx);
                                }),
                            ))
                        })
                        .when(configurable, |row| {
                            row.child(action_button(
                                format!("hc-cfg-toggle-{}", harness.id),
                                if expanded { "Hide" } else { "Configure" },
                                if expanded {
                                    IconName::ChevronDown
                                } else {
                                    IconName::ChevronRight
                                },
                                false,
                                palette,
                                cx.listener(move |this, _, window, cx| {
                                    this.toggle_harness_config(hid.clone(), window, cx);
                                }),
                            ))
                        }),
                ),
        )
        .when(has_strip, |el| {
            el.child(divider(palette)).child(render_inline_strip(
                harness,
                InlineStripProps {
                    display_path,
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
        })
        .when(expanded, |el| {
            el.child(render_harness_drawer(view, harness, palette, mono, cx))
        })
        .into_any_element()
}

fn readiness_pill(label: &'static str, bg: Hsla, fg: Hsla, dot: Option<Hsla>) -> impl IntoElement {
    h_flex()
        .px_2()
        .py(px(2.0))
        .gap(px(5.0))
        .items_center()
        .rounded_full()
        .bg(bg)
        .text_xs()
        .font_medium()
        .text_color(fg)
        .whitespace_nowrap()
        .flex_shrink_0()
        .when_some(dot, |el, color| {
            el.child(div().size(px(6.0)).rounded_full().bg(color))
        })
        .child(label)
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

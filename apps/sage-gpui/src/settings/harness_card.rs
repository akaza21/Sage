//! Curated harness card with status dot pill, inline resolved path + Custom/Config badge,
//! Copy path button, and expandable `Configure` drawer.

use gpui::{
    AnyElement, ClipboardItem, Context, Hsla, IntoElement, ParentElement, SharedString, Styled,
    div, prelude::FluentBuilder, px,
};
use gpui_component::{IconName, StyledExt as _, h_flex};
use sage_domain::harness::{HarnessBinarySource, HarnessBrand, HarnessDefinition};

use super::SettingsView;
use super::harness_drawer::render_harness_drawer;
use super::ui::{action_button, status_badge, subcard};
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
    let saved_ov = view
        .harness_overrides
        .iter()
        .find(|ov| ov.harness_id == harness.id);
    let is_custom_bin = harness.binary_source == Some(HarnessBinarySource::Override)
        || saved_ov.and_then(|o| o.binary_path.as_ref()).is_some();
    let has_custom_cfg = saved_ov.and_then(|o| o.config_dir.as_ref()).is_some();

    let (badge_bg, badge_fg, badge_label) = match harness.install_state.as_str() {
        "available" => (palette.diff_add_bg, palette.success, "Available"),
        "detecting" => (palette.row_selected, palette.warning, "Detecting"),
        "unavailable" => (palette.danger_surface, palette.danger, "Unavailable"),
        _ => (palette.row_selected, palette.text_muted, "Not installed"),
    };
    let version_text = if harness.version_checking {
        Some("checking…".to_owned())
    } else {
        harness.version.as_ref().map(|v| format!("v{v}"))
    };
    let hid = harness.id.clone();
    let sign_in_hid = harness.id.clone();
    let can_sign_in = harness.install_state != "notInstalled" && harness.sign_in.is_some();
    let copy_install_cmd = (harness.install_state == "notInstalled")
        .then(|| harness.install_command.clone())
        .flatten();
    let standalone_cfg_badge = (harness.resolved_path.is_none() && has_custom_cfg)
        .then(|| harness.config_dir_env_var.clone())
        .flatten();

    subcard(palette)
        .gap_2()
        .child(
            h_flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .min_w_0()
                        .child(harness_brand_icon(harness.brand, 16.0, dot_color))
                        .child(
                            div()
                                .text_sm()
                                .font_semibold()
                                .text_color(palette.text_primary)
                                .truncate()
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
                        }),
                )
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(6.0))
                        .flex_shrink_0()
                        .when(is_default, |el| {
                            el.child(status_badge(
                                "Default",
                                palette.accent_surface,
                                palette.accent_text,
                            ))
                        })
                        .child(status_badge(badge_label, badge_bg, badge_fg))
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
        .when(!harness.description.is_empty(), |el| {
            el.child(
                div()
                    .text_xs()
                    .text_color(palette.text_secondary)
                    .child(harness.description.clone()),
            )
        })
        .when_some(harness.resolved_path.clone(), |el, path| {
            let copy_path = path.clone();
            let cfg_badge = has_custom_cfg
                .then(|| harness.config_dir_env_var.clone())
                .flatten();
            el.child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_xs()
                                    .font_family(mono.clone())
                                    .text_color(palette.text_muted)
                                    .truncate()
                                    .child(path),
                            )
                            .when(is_custom_bin, |row| {
                                row.child(status_badge(
                                    "Custom",
                                    palette.accent_surface,
                                    palette.accent_text,
                                ))
                            })
                            .when_some(cfg_badge, |row, env| {
                                row.child(status_badge(
                                    env,
                                    palette.row_selected,
                                    palette.text_secondary,
                                ))
                            }),
                    )
                    .child(action_button(
                        format!("hc-copy-path-{}", harness.id),
                        "Copy path",
                        IconName::Copy,
                        false,
                        palette,
                        cx.listener(move |this, _, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copy_path.clone()));
                            this.push_pw_toast("Copied binary path.", false, cx);
                        }),
                    )),
            )
        })
        .when_some(standalone_cfg_badge, |el, env| {
            el.child(h_flex().items_center().gap(px(6.0)).child(status_badge(
                env,
                palette.row_selected,
                palette.text_secondary,
            )))
        })
        .when(expanded, |el| {
            el.child(render_harness_drawer(view, harness, palette, mono, cx))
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

//! Linear multi-row `HarnessRow` inside grouped Harnesses cards: crisp `18px` brand icon,
//! muted version & path subtitle, calm `Enabled` toggle, subtle `Default` / `Sign in` /
//! `Configure >` controls, inline command strip, and expandable `Configure` drawer.

use gpui::{
    AnyElement, Context, Div, Hsla, InteractiveElement as _, IntoElement, ParentElement,
    SharedString, Stateful, StatefulInteractiveElement as _, Styled, div, prelude::FluentBuilder,
    px,
};
use gpui_component::{IconName, StyledExt as _, h_flex, v_flex};
use sage_db::provider_usage::ProviderUsageSummary;
use sage_domain::harness::{HarnessBinarySource, HarnessDefinition};

use super::SettingsView;
use super::harness_drawer::render_harness_drawer;
use super::harness_readiness::{
    HarnessAuthDisplay, HarnessCardState, card_status_summary, classify_harness_auth,
    classify_harness_readiness, format_unavailable_reason,
};
use super::harness_strip::{InlineStripProps, render_inline_strip};
use super::rows::{copy_button, muted_text, row_title};
use super::ui::{
    action_button, card_row, chevron_button, status_badge, subtle_action_button, switch_control,
};
use sage_gpui_core::theme::{SagePalette, harness_icon, ui_px};
use sage_gpui_core::ui::KeyboardStop as _;
use sage_gpui_core::ui::tinted_icon;

pub(super) fn render_harness_row(
    view: &SettingsView,
    harness: &HarnessDefinition,
    is_default: bool,
    provider_usage: Option<&ProviderUsageSummary>,
    palette: SagePalette,
    mono: &SharedString,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let card_state = classify_harness_readiness(harness);
    let supported = card_state != HarnessCardState::NotSupported;
    let enabled = view.ui_appearance.is_harness_enabled(&harness.id);
    let (saved_bin, saved_cfg) = view.saved_override(&harness.id);
    let is_custom_bin = harness.binary_source == Some(HarnessBinarySource::Override);
    let has_custom_cfg = saved_cfg.is_some();
    let configurable = (supported || saved_bin.is_some() || has_custom_cfg)
        && sage_acp_core::known_harness_spec(&harness.id).is_some();
    let expanded = configurable && view.expanded_harness_id.as_deref() == Some(harness.id.as_str());
    let unusable_choice = view
        .unusable_harness_paths
        .iter()
        .find(|path| saved_bin.as_ref() == Some(*path));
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

    let status_pill = match card_state {
        HarnessCardState::Detecting => {
            Some(("Checking…", palette.row_selected, palette.text_muted))
        }
        HarnessCardState::NeedsSignIn => {
            Some(("Needs sign-in", palette.row_selected, palette.warning))
        }
        HarnessCardState::NeedsSetup => {
            Some(("Needs setup", palette.danger_surface, palette.danger))
        }
        _ => None,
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
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .child(harness_icon(harness, 18.0, &palette)),
                                )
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
                                                .child(row_title(harness.name.clone(), palette))
                                                .when_some(version_text, |el, ver| {
                                                    el.child(
                                                        muted_text(px(11.5), ver, palette)
                                                            .font_family(mono.clone()),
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
                                                .when_some(status_pill, |el, (label, bg, fg)| {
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
                                            muted_text(px(12.0), subtitle_text, palette)
                                                .line_height(ui_px(16.5))
                                                .when(subtitle_is_path, |el| {
                                                    el.font_family(mono.clone()).truncate()
                                                }),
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
                                                s.sign_in_to_harness(sign_in_hid.clone(), cx);
                                            });
                                        }),
                                    ))
                                })
                                .when_some(copy_install_cmd, |row, cmd| {
                                    let install_hid = harness.id.clone();
                                    let install_name = harness.name.clone();
                                    let install_cmd = cmd.clone();
                                    let copy_id = format!("hc-card-install-{}", harness.id);
                                    let told = "Copied install command.";
                                    row.child(action_button(
                                        format!("hc-install-{}", harness.id),
                                        "Install",
                                        IconName::SquareTerminal,
                                        false,
                                        palette,
                                        cx.listener(move |this, _, _, cx| {
                                            this.state.update(cx, |s, cx| {
                                                s.install_harness_in_terminal(
                                                    install_hid.clone(),
                                                    install_name.clone(),
                                                    install_cmd.clone(),
                                                    cx,
                                                );
                                            });
                                        }),
                                    ))
                                    .child(copy_button(
                                        copy_id,
                                        "Copy install",
                                        cmd,
                                        told,
                                        palette,
                                        cx,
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
                                .when(supported, |row| {
                                    row.child(div().pl(px(4.0)).child({
                                        // S-019 / N-014: uninstalled or NeedsSetup harnesses show toggle OFF and disabled.
                                        let unavailable = matches!(
                                            card_state,
                                            HarnessCardState::NotInstalled
                                                | HarnessCardState::NeedsSetup
                                        );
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
                                        if unavailable {
                                            div().opacity(0.45).child(sw).into_any_element()
                                        } else {
                                            sw.into_any_element()
                                        }
                                    }))
                                }),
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
                .border_color(palette.hairline_strong)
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
            el.child(tinted_icon(IconName::Check, 11.5, palette.accent_text))
        })
}

//! Expandable `Configure` drawer inside a `HarnessCard`: binary path override
//! (Browse / Verify / Save / Reset), config dir override, version/update details,
//! and sign-in/install commands.

use gpui::{
    AnyElement, ClipboardItem, Context, IntoElement, ParentElement, SharedString, Styled, div,
    prelude::FluentBuilder, px,
};
use gpui_component::{Icon, IconName, Sizable as _, StyledExt as _, h_flex, input::Input, v_flex};
use sage_domain::harness::HarnessDefinition;

use super::SettingsView;
use super::harness_readiness::format_unavailable_reason;
use super::ui::{action_button, divider, meta_kv};
use crate::theme::SagePalette;

pub(super) fn render_harness_drawer(
    view: &SettingsView,
    harness: &HarnessDefinition,
    palette: SagePalette,
    mono: &SharedString,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let hid = harness.id.clone();
    let saved_ov = view
        .harness_overrides
        .iter()
        .find(|ov| ov.harness_id == harness.id);
    let saved_bin = saved_ov
        .and_then(|o| o.binary_path.as_deref())
        .unwrap_or("");
    let saved_cfg = saved_ov.and_then(|o| o.config_dir.as_deref()).unwrap_or("");
    let current_bin = view.harness_bin_input.read(cx).value().trim().to_owned();
    let current_cfg = view.harness_cfg_input.read(cx).value().trim().to_owned();
    let has_bin_override = !saved_bin.is_empty();
    let has_cfg_override = !saved_cfg.is_empty();
    let bin_dirty = current_bin != saved_bin;
    let cfg_dirty = current_cfg != saved_cfg;
    let verifying = view.harness_verifying;

    let hid_save_bin = hid.clone();
    let hid_reset_bin = hid.clone();
    let hid_save_cfg = hid.clone();
    let hid_reset_cfg = hid.clone();

    let verify_banner = view.harness_verify_result.as_ref().map(|res| match res {
        Ok(verified) => {
            let detail = format!("Verified: {}", verified.version_output);
            h_flex()
                .px_2p5()
                .py(px(6.0))
                .gap(px(6.0))
                .items_center()
                .rounded(px(7.0))
                .bg(palette.diff_add_bg)
                .child(
                    Icon::new(IconName::CircleCheck)
                        .xsmall()
                        .text_color(palette.success),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_xs()
                        .font_family(mono.clone())
                        .text_color(palette.success)
                        .truncate()
                        .child(detail),
                )
                .into_any_element()
        }
        Err(err) => h_flex()
            .px_2p5()
            .py(px(6.0))
            .gap(px(6.0))
            .items_center()
            .rounded(px(7.0))
            .bg(palette.danger_surface)
            .child(
                Icon::new(IconName::CircleX)
                    .xsmall()
                    .text_color(palette.danger),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_xs()
                    .text_color(palette.danger)
                    .child(err.clone()),
            )
            .into_any_element(),
    });

    let has_version_details = harness.version.is_some()
        || harness.bound_version.is_some()
        || harness.latest_version.is_some()
        || harness.update.is_some();

    v_flex()
        .pt_2()
        .gap_3()
        .child(divider(palette))
        .child(
            v_flex()
                .gap(px(6.0))
                .child(
                    div()
                        .text_xs()
                        .font_semibold()
                        .text_color(palette.text_secondary)
                        .child("Binary Path Override"),
                )
                .child(
                    div().text_xs().text_color(palette.text_muted).child(
                        "Point Sage directly to the harness executable (.exe, .cmd, or .bat) if auto-discovery misses your PATH.",
                    ),
                )
                .child(
                    h_flex()
                        .gap(px(6.0))
                        .items_center()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .px_2()
                                .py(px(2.0))
                                .rounded(px(7.0))
                                .bg(palette.composer)
                                .border_1()
                                .border_color(palette.hairline_strong)
                                .child(
                                    Input::new(&view.harness_bin_input)
                                        .small()
                                        .appearance(false)
                                        .bordered(false)
                                        .cleanable(true),
                                ),
                        )
                        .child(action_button(
                            format!("hc-browse-bin-{hid}"),
                            "Browse…",
                            IconName::FolderOpen,
                            false,
                            palette,
                            cx.listener(|this, _, window, cx| this.browse_harness_binary(window, cx)),
                        )),
                )
                .child(
                    h_flex()
                        .gap(px(6.0))
                        .flex_wrap()
                        .items_center()
                        .child(action_button(
                            format!("hc-verify-bin-{hid}"),
                            if verifying { "Verifying…" } else { "Verify" },
                            IconName::Check,
                            verifying || current_bin.is_empty(),
                            palette,
                            cx.listener(|this, _, _, cx| this.verify_harness_binary(cx)),
                        ))
                        .child(action_button(
                            format!("hc-save-bin-{hid}"),
                            "Save",
                            IconName::Check,
                            !bin_dirty,
                            palette,
                            cx.listener(move |this, _, _, cx| {
                                this.save_harness_binary(hid_save_bin.clone(), cx);
                            }),
                        ))
                        .when(has_bin_override, |row| {
                            row.child(action_button(
                                format!("hc-reset-bin-{hid}"),
                                "Reset to auto",
                                IconName::Undo2,
                                false,
                                palette,
                                cx.listener(move |this, _, window, cx| {
                                    this.reset_harness_binary(hid_reset_bin.clone(), window, cx);
                                }),
                            ))
                        }),
                )
                .when_some(verify_banner, |col, banner| col.child(banner)),
        )
        .when_some(harness.config_dir_env_var.clone(), |col, env_var| {
            col.child(divider(palette)).child(
                v_flex()
                    .gap(px(6.0))
                    .child(
                        div()
                            .text_xs()
                            .font_semibold()
                            .text_color(palette.text_secondary)
                            .child(format!("Config Directory ({env_var})")),
                    )
                    .child(
                        h_flex()
                            .gap(px(6.0))
                            .items_center()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .px_2()
                                    .py(px(2.0))
                                    .rounded(px(7.0))
                                    .bg(palette.composer)
                                    .border_1()
                                    .border_color(palette.hairline_strong)
                                    .child(
                                        Input::new(&view.harness_cfg_input)
                                            .small()
                                            .appearance(false)
                                            .bordered(false)
                                            .cleanable(true),
                                    ),
                            )
                            .child(action_button(
                                format!("hc-browse-cfg-{hid}"),
                                "Browse…",
                                IconName::FolderOpen,
                                false,
                                palette,
                                cx.listener(|this, _, window, cx| {
                                    this.browse_harness_config_dir(window, cx);
                                }),
                            ))
                            .child(action_button(
                                format!("hc-save-cfg-{hid}"),
                                "Save",
                                IconName::Check,
                                !cfg_dirty,
                                palette,
                                cx.listener(move |this, _, _, cx| {
                                    this.save_harness_config_dir(hid_save_cfg.clone(), cx);
                                }),
                            ))
                            .when(has_cfg_override, |row| {
                                row.child(action_button(
                                    format!("hc-reset-cfg-{hid}"),
                                    "Reset",
                                    IconName::Undo2,
                                    false,
                                    palette,
                                    cx.listener(move |this, _, window, cx| {
                                        this.reset_harness_config_dir(
                                            hid_reset_cfg.clone(),
                                            window,
                                            cx,
                                        );
                                    }),
                                ))
                            }),
                    )
                    .when_some(view.harness_cfg_error.clone(), |col, err| {
                        col.child(div().text_xs().text_color(palette.danger).child(err))
                    }),
            )
        })
        .when(has_version_details, |col| {
            col.child(divider(palette)).child(render_version_details(
                harness, palette, mono, cx,
            ))
        })
        .when_some(harness.sign_in.clone(), |col, sign_in| {
            let sign_hid = hid.clone();
            col.child(divider(palette)).child(
                v_flex()
                    .gap(px(4.0))
                    .child(
                        h_flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(div().flex_1().min_w_0().child(meta_kv(
                                "Sign-in",
                                sign_in.command,
                                palette,
                                mono,
                            )))
                            .child(action_button(
                                format!("hc-drawer-signin-{hid}"),
                                "Run in terminal",
                                IconName::SquareTerminal,
                                false,
                                palette,
                                cx.listener(move |this, _, _, cx| {
                                    this.state.update(cx, |s, cx| {
                                        s.start_harness_sign_in_async(sign_hid.clone(), cx);
                                    });
                                }),
                            )),
                    )
                    .when(!sign_in.hint.trim().is_empty(), |el| {
                        el.child(
                            div()
                                .text_xs()
                                .text_color(palette.text_muted)
                                .child(sign_in.hint),
                        )
                    }),
            )
        })
        .when_some(harness.install_command.clone(), |col, cmd| {
            let copy_cmd = cmd.clone();
            col.child(divider(palette)).child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(div().flex_1().min_w_0().child(meta_kv(
                        "Install",
                        cmd,
                        palette,
                        mono,
                    )))
                    .child(action_button(
                        format!("hc-copy-install-{hid}"),
                        "Copy",
                        IconName::Copy,
                        false,
                        palette,
                        cx.listener(move |this, _, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copy_cmd.clone()));
                            this.push_pw_toast("Copied install command.", false, cx);
                        }),
                    )),
            )
        })
        .when_some(harness.unavailable_reason, |col, reason| {
            col.child(
                div()
                    .text_xs()
                    .text_color(palette.danger)
                    .child(format_unavailable_reason(reason)),
            )
        })
        .into_any_element()
}

fn render_version_details(
    harness: &HarnessDefinition,
    palette: SagePalette,
    mono: &SharedString,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let mut summary_parts = Vec::new();
    if let Some(v) = harness.version.as_deref() {
        summary_parts.push(format!("Installed v{v}"));
    }
    if let Some(b) = harness.bound_version.as_deref()
        && Some(b) != harness.version.as_deref()
    {
        summary_parts.push(format!("Sage runs v{b}"));
    }
    if let Some(latest) = harness.latest_version.as_deref() {
        summary_parts.push(format!("Latest v{latest}"));
    }
    let summary = summary_parts.join(" · ");
    let hid = harness.id.clone();

    v_flex()
        .gap(px(4.0))
        .when(!summary.is_empty(), |col| {
            col.child(meta_kv("Versions", summary, palette, mono))
        })
        .when_some(harness.update.clone(), |col, update| {
            let copy_cmd = update.command.clone();
            let unlocks = (!update.unlocks.is_empty())
                .then(|| format!("Updating adds: {}", update.unlocks.join(", ")));
            col.child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(div().flex_1().min_w_0().child(meta_kv(
                        "Update",
                        update.command,
                        palette,
                        mono,
                    )))
                    .child(action_button(
                        format!("hc-copy-update-{hid}"),
                        "Copy",
                        IconName::Copy,
                        false,
                        palette,
                        cx.listener(move |this, _, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copy_cmd.clone()));
                            this.push_pw_toast("Copied update command.", false, cx);
                        }),
                    )),
            )
            .when_some(unlocks, |el, text| {
                el.child(div().text_xs().text_color(palette.text_muted).child(text))
            })
        })
        .into_any_element()
}

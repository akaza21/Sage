//! Expandable `Configure` drawer inside a `HarnessCard`: binary path override
//! (Browse / Verify / Save / Reset to auto), config dir override, and install/sign-in details.

use gpui::{
    AnyElement, ClipboardItem, Context, IntoElement, ParentElement, SharedString, Styled, div,
    prelude::FluentBuilder, px,
};
use gpui_component::{Icon, IconName, Sizable as _, StyledExt as _, h_flex, input::Input, v_flex};
use sage_domain::harness::{HarnessDefinition, HarnessUnavailableReason};

use super::SettingsView;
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
    let has_bin_override = saved_ov.and_then(|o| o.binary_path.as_ref()).is_some();
    let has_cfg_override = saved_ov.and_then(|o| o.config_dir.as_ref()).is_some();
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
                    div()
                        .text_xs()
                        .text_color(palette.text_muted)
                        .child(
                            "Point Sage directly to the harness executable (.exe or .cmd) if auto-discovery misses your PATH.",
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
                            verifying,
                            palette,
                            cx.listener(|this, _, _, cx| this.verify_harness_binary(cx)),
                        ))
                        .child(action_button(
                            format!("hc-save-bin-{hid}"),
                            "Save",
                            IconName::Check,
                            false,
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
                                false,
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
        .when_some(harness.sign_in.clone(), |col, sign_in| {
            let sign_hid = hid.clone();
            col.child(divider(palette)).child(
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
                        "Run in Terminal",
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
                    .text_color(palette.text_muted)
                    .child(format_unavailable_reason(reason)),
            )
        })
        .into_any_element()
}

fn format_unavailable_reason(reason: HarnessUnavailableReason) -> &'static str {
    match reason {
        HarnessUnavailableReason::PlatformUnsupported => {
            "This harness is not supported on this platform."
        }
        HarnessUnavailableReason::ObservationOnly => {
            "Detected on disk; protocol integration is not yet enabled."
        }
        HarnessUnavailableReason::AdmissionIncomplete => {
            "Harness binary found, but verification did not complete."
        }
        HarnessUnavailableReason::DriftDetected => {
            "Binary changed on disk; click Refresh discovery to re-verify."
        }
        HarnessUnavailableReason::AdapterAbsent => {
            "Required CLI package or bridge files were not found."
        }
        HarnessUnavailableReason::AdapterVersionUnreadable => {
            "Could not read a valid version from the executable."
        }
        HarnessUnavailableReason::NodeAbsent => "Node.js runtime was not found on PATH.",
        HarnessUnavailableReason::NodeVersionUnreadable => {
            "Could not read Node.js version from the detected runtime."
        }
        HarnessUnavailableReason::NodeEngineMismatch => {
            "Installed Node.js version does not satisfy this harness's engines.node requirement."
        }
        HarnessUnavailableReason::VersionTooOld => {
            "Installed CLI version is too old; update to a newer release."
        }
        HarnessUnavailableReason::CandidateInvalid => {
            "Executable path failed local security validation."
        }
        HarnessUnavailableReason::CapabilityProjectionUnavailable => {
            "Could not load protocol capabilities for this harness."
        }
        HarnessUnavailableReason::NoNativeAcpEndpoint => {
            "This CLI does not expose a compatible native ACP endpoint."
        }
        HarnessUnavailableReason::AcpProbeUncharacterised => {
            "Could not verify ACP compatibility with this binary."
        }
        HarnessUnavailableReason::BindingMissing => {
            "No runtime binding is registered for this harness."
        }
    }
}

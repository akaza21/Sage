//! Expandable `Configure` drawer inside a `HarnessRow`: binary path override
//! (Browse / Verify / Save / Reset), config dir override, version/update details,
//! and sign-in/install commands.

use gpui::{
    AnyElement, Context, Div, IntoElement, ParentElement, SharedString, Styled, div,
    prelude::FluentBuilder, px,
};
use gpui_component::{Icon, IconName, Sizable as _, StyledExt as _, h_flex, input::Input, v_flex};
use sage_domain::harness::HarnessDefinition;

use super::SettingsView;
use super::harness_readiness::format_unavailable_reason;
use super::rows::{copy_button, error_text, input_well, muted_text};
use super::ui::{action_button, divider, meta_kv};
use crate::theme::SagePalette;

pub(super) fn render_harness_drawer(
    view: &SettingsView,
    harness: &HarnessDefinition,
    signed_in: bool,
    palette: SagePalette,
    mono: &SharedString,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let hid = harness.id.clone();
    let (saved_bin, saved_cfg) = view.saved_override(&hid);
    let (saved_bin, saved_cfg) = (saved_bin.unwrap_or_default(), saved_cfg.unwrap_or_default());
    let current_bin = view.harness_bin_input.read(cx).value().trim().to_owned();
    let current_cfg = view.harness_cfg_input.read(cx).value().trim().to_owned();
    let bin_dirty = current_bin != saved_bin;
    let cfg_dirty = current_cfg != saved_cfg;
    let verifying = view.harness_verifying;

    let hid_save_bin = hid.clone();
    let hid_reset_bin = hid.clone();
    let hid_save_cfg = hid.clone();
    let hid_reset_cfg = hid.clone();

    let verify_banner = view.harness_verify_result.as_ref().map(|res| {
        let (icon, tint, bg) = match res {
            Ok(_) => (IconName::CircleCheck, palette.success, palette.diff_add_bg),
            Err(_) => (IconName::CircleX, palette.danger, palette.danger_surface),
        };
        let text = match res {
            Ok(verified) => {
                let found = format!("Verified: {}", verified.version_output);
                (muted_text(px(12.0), found, palette).font_family(mono.clone())).truncate()
            }
            Err(err) => muted_text(px(12.0), err.clone(), palette),
        };
        h_flex()
            .px(px(10.0))
            .py(px(6.0))
            .gap(px(6.0))
            .items_center()
            .rounded(px(7.0))
            .bg(bg)
            .child(Icon::new(icon).xsmall().text_color(tint))
            .child(text.flex_1().min_w_0().text_color(tint))
    });

    let has_version_details = harness.version.is_some()
        || harness.bound_version.is_some()
        || harness.latest_version.is_some()
        || harness.update.is_some();
    v_flex()
        .w_full()
        .bg(palette.well())
        .border_t_1()
        .border_color(palette.hairline)
        .px(px(16.0))
        .py(px(14.0))
        .gap(px(12.0))
        .child(
            v_flex()
                .gap(px(6.0))
                .child(drawer_title("Binary Path Override", palette))
                .child(muted_text(
                    px(12.0),
                    "Point Sage directly to the executable if auto-discovery misses your PATH.",
                    palette,
                ))
                .child(
                    h_flex()
                        .gap(px(6.0))
                        .items_center()
                        .child(
                            input_well(
                                Input::new(&view.harness_bin_input).cleanable(true),
                                palette.subcard,
                                palette,
                            )
                            .flex_1()
                            .min_w(px(180.0)),
                        )
                        .child(action_button(
                            format!("hc-browse-bin-{hid}"),
                            "Browse…",
                            IconName::FolderOpen,
                            false,
                            palette,
                            cx.listener(|this, _, window, cx| {
                                this.browse_harness_binary(window, cx)
                            }),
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
                                this.save_harness_binary(&hid_save_bin, cx);
                            }),
                        ))
                        .when(!saved_bin.is_empty(), |row| {
                            row.child(action_button(
                                format!("hc-reset-bin-{hid}"),
                                "Reset to auto",
                                IconName::Undo2,
                                false,
                                palette,
                                cx.listener(move |this, _, window, cx| {
                                    this.reset_harness_binary(&hid_reset_bin, window, cx);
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
                    .child(drawer_title(
                        format!("Config Directory ({env_var})"),
                        palette,
                    ))
                    .child(
                        h_flex()
                            .gap(px(6.0))
                            .items_center()
                            .flex_wrap()
                            .child(
                                input_well(
                                    Input::new(&view.harness_cfg_input).cleanable(true),
                                    palette.subcard,
                                    palette,
                                )
                                .flex_1()
                                .min_w(px(180.0)),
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
                                    this.save_harness_config_dir(&hid_save_cfg, cx);
                                }),
                            ))
                            .when(!saved_cfg.is_empty(), |row| {
                                row.child(action_button(
                                    format!("hc-reset-cfg-{hid}"),
                                    "Reset",
                                    IconName::Undo2,
                                    false,
                                    palette,
                                    cx.listener(move |this, _, window, cx| {
                                        this.reset_harness_config_dir(&hid_reset_cfg, window, cx);
                                    }),
                                ))
                            }),
                    )
                    .when_some(view.harness_cfg_error.clone(), |col, err| {
                        col.child(error_text(err, palette))
                    }),
            )
        })
        .children(harness.binding_id.as_ref().and(view.harness_mcp.clone()))
        .when(has_version_details, |col| {
            col.child(divider(palette))
                .child(render_version_details(harness, palette, mono, cx))
        })
        .when_some(harness.sign_in.clone(), |col, sign_in| {
            let sign_hid = hid.clone();
            col.child(divider(palette)).child(
                v_flex()
                    .gap(px(4.0))
                    .child(
                        command_row("Sign-in", sign_in.command, palette, mono).child(
                            action_button(
                                format!("hc-drawer-signin-{hid}"),
                                if signed_in {
                                    "Switch account"
                                } else {
                                    "Run in terminal"
                                },
                                IconName::SquareTerminal,
                                false,
                                palette,
                                cx.listener(move |this, _, _, cx| {
                                    this.state.update(cx, |s, cx| {
                                        s.start_harness_sign_in_async(sign_hid.clone(), cx);
                                    });
                                }),
                            ),
                        ),
                    )
                    .when(!sign_in.hint.trim().is_empty(), |el| {
                        el.child(muted_text(px(12.0), sign_in.hint, palette))
                    }),
            )
        })
        .when_some(harness.install_command.clone(), |col, cmd| {
            let id = format!("hc-copy-install-{hid}");
            let told = "Copied install command.";
            let copy = copy_button(id, "Copy", cmd.clone(), told, palette, cx);
            col.child(divider(palette))
                .child(command_row("Install", cmd, palette, mono).child(copy))
        })
        .when_some(harness.unavailable_reason, |col, reason| {
            col.child(error_text(format_unavailable_reason(reason), palette))
        })
        .into_any_element()
}

pub(super) fn drawer_title(text: impl Into<SharedString>, palette: SagePalette) -> Div {
    muted_text(px(12.5), text, palette)
        .font_medium()
        .text_color(palette.text_primary)
}

fn command_row(
    label: &'static str,
    command: String,
    palette: SagePalette,
    mono: &SharedString,
) -> Div {
    let command = meta_kv(label, command, palette, mono);
    h_flex()
        .items_center()
        .justify_between()
        .gap_2()
        .child(div().flex_1().min_w_0().child(command))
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
        .gap(px(6.0))
        .when(!summary.is_empty(), |col| {
            col.child(meta_kv("Versions", summary, palette, mono))
        })
        .when_some(harness.update.clone(), |col, update| {
            let id = format!("hc-copy-update-{hid}");
            let told = "Copied update command.";
            let copy = copy_button(id, "Copy", update.command.clone(), told, palette, cx);
            let unlocks = (!update.unlocks.is_empty())
                .then(|| format!("Updating adds: {}", update.unlocks.join(", ")));
            col.child(command_row("Update", update.command, palette, mono).child(copy))
                .when_some(unlocks, |el, text| {
                    el.child(muted_text(px(12.0), text, palette))
                })
        })
        .into_any_element()
}

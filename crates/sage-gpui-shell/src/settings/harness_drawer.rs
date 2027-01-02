//! Expandable `Configure` drawer inside a `HarnessRow`: binary path override
//! (Browse / Verify / Save / Reset), config dir override, version/update details,
//! and sign-in/install commands.

use gpui::{
    AnyElement, Context, Div, Entity, IntoElement, ParentElement, SharedString, Styled, Window,
    div, prelude::FluentBuilder, px,
};
use gpui_component::{
    Icon, IconName, Sizable as _, h_flex,
    input::{Input, InputState},
    v_flex,
};
use sage_domain::harness::HarnessDefinition;

use super::SettingsView;
use super::harness_access::render_harness_access;
use super::harness_readiness::format_unavailable_reason;
use super::rows::{buttons, copy_button, drawer_title, error_text, input_well, muted_text};
use super::ui::{action_button, divider, meta_kv};
use sage_gpui_core::loading::busy_button;
use sage_gpui_core::theme::SagePalette;
use sage_gpui_core::ui::CanDisable;

pub(super) fn render_harness_drawer(
    view: &SettingsView,
    harness: &HarnessDefinition,
    signed_in: bool,
    palette: SagePalette,
    mono: &SharedString,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let hid = harness.id.clone();
    let has_sign_in_window = view.state.read(cx).has_sign_in_window(&hid);
    let (saved_bin, saved_cfg) = view.saved_override(&hid);
    let (saved_bin, saved_cfg) = (saved_bin.unwrap_or_default(), saved_cfg.unwrap_or_default());
    let current_bin = view.harness_bin_input.read(cx).value().trim().to_owned();
    let current_cfg = view.harness_cfg_input.read(cx).value().trim().to_owned();
    let verifying = view.harness_verifying;

    let verify_banner = view.harness_verify_result.as_ref().map(|res| {
        let (icon, tint, bg) = match res {
            Ok(_) => (IconName::CircleCheck, palette.success, palette.diff_add_bg),
            Err(_) => (
                IconName::CircleAlert,
                palette.danger,
                palette.danger_surface,
            ),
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
        .when(!harness.access_modes.is_empty(), |col| {
            col.child(render_harness_access(view, harness, palette, cx))
                .child(divider(palette))
        })
        .child(
            v_flex()
                .gap(px(6.0))
                .child(drawer_title("Binary Path Override", palette))
                .child(muted_text(
                    px(12.0),
                    "Point Sage directly to the executable if auto-discovery misses your PATH.",
                    palette,
                ))
                .child(path_row(
                    &view.harness_bin_input,
                    format!("hc-browse-bin-{hid}"),
                    SettingsView::browse_harness_binary,
                    palette,
                    cx,
                ))
                .child(
                    buttons([if verifying {
                        busy_button(format!("hc-verify-bin-{hid}"), "Verifying…", palette)
                    } else {
                        action_button(
                            format!("hc-verify-bin-{hid}"),
                            "Verify",
                            IconName::Check,
                            verifying || current_bin.is_empty(),
                            palette,
                            cx.listener(|this, _, _, cx| this.verify_harness_binary(cx)),
                        )
                    }])
                    .children(save_and_reset(
                        ("bin", &hid),
                        current_bin != saved_bin,
                        (!saved_bin.is_empty()).then_some("Reset to auto"),
                        SettingsView::save_harness_binary,
                        SettingsView::reset_harness_binary,
                        palette,
                        cx,
                    )),
                )
                .children(verify_banner),
        )
        .when_some(harness.config_dir_env_var.clone(), |col, env_var| {
            let title = format!("Config Directory ({env_var})");
            let row = path_row(
                &view.harness_cfg_input,
                format!("hc-browse-cfg-{hid}"),
                SettingsView::browse_harness_config_dir,
                palette,
                cx,
            );
            let error = view.harness_cfg_error.clone();
            col.child(divider(palette)).child(
                v_flex()
                    .gap(px(6.0))
                    .child(drawer_title(title, palette))
                    .child(row.children(save_and_reset(
                        ("cfg", &hid),
                        current_cfg != saved_cfg,
                        (!saved_cfg.is_empty()).then_some("Reset"),
                        SettingsView::save_harness_config_dir,
                        SettingsView::reset_harness_config_dir,
                        palette,
                        cx,
                    )))
                    .children(error.map(|error| error_text(error, palette))),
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
                                } else if has_sign_in_window {
                                    "Sign in"
                                } else {
                                    "Run in terminal"
                                },
                                IconName::SquareTerminal,
                                false,
                                palette,
                                cx.listener(move |this, _, _, cx| {
                                    this.state.update(cx, |s, cx| {
                                        s.sign_in_to_harness(sign_hid.clone(), cx);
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
            let run_hid = hid.clone();
            let run_name = harness.name.clone();
            let run_cmd = cmd.clone();
            let install = action_button(
                format!("hc-drawer-install-{hid}"),
                "Install",
                IconName::SquareTerminal,
                false,
                palette,
                cx.listener(move |this, _, _, cx| {
                    this.state.update(cx, |s, cx| {
                        s.install_harness_in_terminal(
                            run_hid.clone(),
                            run_name.clone(),
                            run_cmd.clone(),
                            cx,
                        );
                    });
                }),
            );
            let actions = h_flex().items_center().gap(px(6.0)).flex_shrink_0();
            col.child(divider(palette)).child(
                command_row("Install", cmd, palette, mono)
                    .child(actions.child(install).child(copy)),
            )
        })
        .when_some(harness.unavailable_reason, |col, reason| {
            col.child(error_text(format_unavailable_reason(reason), palette))
        })
        .into_any_element()
}

fn path_row(
    input: &Entity<InputState>,
    browse_id: String,
    browse: fn(&mut SettingsView, &mut Window, &mut Context<SettingsView>),
    palette: SagePalette,
    cx: &Context<SettingsView>,
) -> Div {
    let input = Input::new(input).cleanable(true);
    h_flex()
        .flex_wrap()
        .gap(px(6.0))
        .child(
            input_well(input, palette.subcard, palette)
                .flex_1()
                .min_w(px(180.0)),
        )
        .child(action_button(
            browse_id,
            "Browse…",
            IconName::FolderOpen,
            false,
            palette,
            cx.listener(move |this, _, window, cx| browse(this, window, cx)),
        ))
}

fn save_and_reset(
    (path, harness_id): (&str, &str),
    is_changed: bool,
    reset_label: Option<&'static str>,
    save: fn(&mut SettingsView, &str, &mut Context<SettingsView>),
    reset: fn(&mut SettingsView, &str, &mut Window, &mut Context<SettingsView>),
    palette: SagePalette,
    cx: &Context<SettingsView>,
) -> Vec<CanDisable> {
    let (saved, cleared) = (harness_id.to_owned(), harness_id.to_owned());
    let save = action_button(
        format!("hc-save-{path}-{harness_id}"),
        "Save",
        IconName::Check,
        !is_changed,
        palette,
        cx.listener(move |this, _, _, cx| save(this, &saved, cx)),
    );
    let reset = reset_label.map(|label| {
        action_button(
            format!("hc-reset-{path}-{harness_id}"),
            label,
            IconName::Undo2,
            false,
            palette,
            cx.listener(move |this, _, window, cx| reset(this, &cleared, window, cx)),
        )
    });
    [save].into_iter().chain(reset).collect()
}

fn command_row(
    label: &'static str,
    command: String,
    palette: SagePalette,
    mono: &SharedString,
) -> Div {
    let command = meta_kv(label, command, palette, mono);
    h_flex()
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
    let installed = harness.version.as_ref();
    let bound = harness.bound_version.as_ref();
    let summary = [
        installed.map(|version| format!("Installed v{version}")),
        (bound.filter(|bound| Some(*bound) != installed))
            .map(|bound| format!("Sage runs v{bound}")),
        (harness.latest_version.as_ref()).map(|latest| format!("Latest v{latest}")),
    ];
    let summary: Vec<_> = summary.into_iter().flatten().collect();
    let summary = summary.join(" · ");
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
            let run_hid = hid.clone();
            let run_name = harness.name.clone();
            let run_cmd = update.command.clone();
            let run_update = action_button(
                format!("hc-drawer-update-{hid}"),
                "Update",
                IconName::SquareTerminal,
                false,
                palette,
                cx.listener(move |this, _, _, cx| {
                    this.state.update(cx, |s, cx| {
                        s.update_harness_in_terminal(
                            run_hid.clone(),
                            run_name.clone(),
                            run_cmd.clone(),
                            cx,
                        );
                    });
                }),
            );
            let actions = h_flex().items_center().gap(px(6.0)).flex_shrink_0();
            let unlocks = (!update.unlocks.is_empty())
                .then(|| format!("Updating adds: {}", update.unlocks.join(", ")));
            col.child(
                command_row("Update", update.command, palette, mono)
                    .child(actions.child(run_update).child(copy)),
            )
            .when_some(unlocks, |el, text| {
                el.child(muted_text(px(12.0), text, palette))
            })
        })
        .into_any_element()
}

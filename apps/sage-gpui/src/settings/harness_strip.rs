//! Compact inline metadata & command strip for a `HarnessRow`: custom override badges,
//! explicit setup-issue banner, sign-in command strip, and install command strip.

use gpui::{
    AnyElement, Context, IntoElement, ParentElement, SharedString, Styled, div,
    prelude::FluentBuilder, px,
};
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};
use sage_domain::harness::HarnessDefinition;

use super::SettingsView;
use super::ui::{action_button, status_badge};
use crate::theme::SagePalette;
use crate::ui::copy_and_toast;

pub(super) struct InlineStripProps {
    pub display_path: Option<String>,
    pub is_custom_bin: bool,
    pub has_custom_cfg: bool,
    pub inline_issue: Option<&'static str>,
    pub inline_signin_cmd: Option<String>,
    pub inline_install_cmd: Option<String>,
}

pub(super) fn render_inline_strip(
    harness: &HarnessDefinition,
    props: InlineStripProps,
    palette: SagePalette,
    mono: &SharedString,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let cfg_badge = props
        .has_custom_cfg
        .then(|| harness.config_dir_env_var.clone())
        .flatten();
    let hid = harness.id.clone();
    let well_bg = if palette.is_dark {
        palette.card
    } else {
        palette.window
    };

    v_flex()
        .pl(px(30.0))
        .gap(px(6.0))
        .when_some(props.display_path, |col, path| {
            let copy_path = path.clone();
            col.child(
                h_flex()
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(7.0))
                    .bg(well_bg)
                    .border_1()
                    .border_color(palette.hairline)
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
                                    .text_size(px(11.5))
                                    .font_family(mono.clone())
                                    .text_color(palette.text_muted)
                                    .truncate()
                                    .child(path),
                            )
                            .when(props.is_custom_bin, |row| {
                                row.child(status_badge(
                                    "Custom",
                                    palette.accent_surface,
                                    palette.accent_text,
                                ))
                            })
                            .when_some(cfg_badge.clone(), |row, env| {
                                row.child(status_badge(
                                    env,
                                    palette.row_selected,
                                    palette.text_secondary,
                                ))
                            }),
                    )
                    .child(action_button(
                        format!("hc-copy-path-{hid}"),
                        "Copy path",
                        IconName::Copy,
                        false,
                        palette,
                        cx.listener(move |this, _, _, cx| {
                            copy_and_toast(
                                &this.state,
                                copy_path.clone(),
                                "Copied binary path.",
                                cx,
                            );
                        }),
                    )),
            )
        })
        .when_some(props.inline_issue, |col, issue| {
            col.child(
                h_flex()
                    .px(px(10.0))
                    .py(px(7.0))
                    .gap(px(8.0))
                    .items_center()
                    .rounded(px(7.0))
                    .bg(palette.danger_surface)
                    .child(
                        Icon::new(IconName::TriangleAlert)
                            .xsmall()
                            .text_color(palette.danger),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(12.0))
                            .text_color(palette.danger)
                            .child(issue),
                    ),
            )
        })
        .when_some(props.inline_signin_cmd, |col, cmd| {
            let copy_cmd = cmd.clone();
            let run_hid = hid.clone();
            col.child(
                h_flex()
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(7.0))
                    .bg(well_bg)
                    .border_1()
                    .border_color(palette.hairline)
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(11.5))
                            .font_family(mono.clone())
                            .text_color(palette.text_secondary)
                            .truncate()
                            .child(cmd),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(6.0))
                            .flex_shrink_0()
                            .child(action_button(
                                format!("hc-inline-run-signin-{hid}"),
                                "Run",
                                IconName::SquareTerminal,
                                false,
                                palette,
                                cx.listener(move |this, _, _, cx| {
                                    this.state.update(cx, |s, cx| {
                                        s.start_harness_sign_in_async(run_hid.clone(), cx);
                                    });
                                }),
                            ))
                            .child(action_button(
                                format!("hc-inline-copy-signin-{hid}"),
                                "Copy",
                                IconName::Copy,
                                false,
                                palette,
                                cx.listener(move |this, _, _, cx| {
                                    copy_and_toast(
                                        &this.state,
                                        copy_cmd.clone(),
                                        "Copied sign-in command.",
                                        cx,
                                    );
                                }),
                            )),
                    ),
            )
        })
        .when_some(props.inline_install_cmd, |col, cmd| {
            let copy_cmd = cmd.clone();
            col.child(
                h_flex()
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(7.0))
                    .bg(well_bg)
                    .border_1()
                    .border_color(palette.hairline)
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(11.5))
                            .font_family(mono.clone())
                            .text_color(palette.text_muted)
                            .truncate()
                            .child(cmd),
                    )
                    .child(action_button(
                        format!("hc-inline-copy-install-{hid}"),
                        "Copy",
                        IconName::Copy,
                        false,
                        palette,
                        cx.listener(move |this, _, _, cx| {
                            copy_and_toast(
                                &this.state,
                                copy_cmd.clone(),
                                "Copied install command.",
                                cx,
                            );
                        }),
                    )),
            )
        })
        .into_any_element()
}

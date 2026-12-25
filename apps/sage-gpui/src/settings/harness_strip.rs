//! Compact inline metadata & command strip for a `HarnessRow`: custom override badges,
//! explicit setup-issue banner, sign-in command strip, and install command strip.

use gpui::{
    AnyElement, Context, Div, Hsla, IntoElement, ParentElement, SharedString, Styled, div,
    prelude::FluentBuilder, px,
};
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};
use sage_domain::harness::HarnessDefinition;

use super::SettingsView;
use super::rows::{copy_button, error_text};
use super::ui::{action_button, status_badge};
use crate::theme::SagePalette;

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
    let hid = &harness.id;
    let (muted, secondary) = (palette.text_muted, palette.text_secondary);

    v_flex()
        .pl(px(30.0))
        .gap(px(6.0))
        .when_some(props.display_path, |col, path| {
            let id = format!("hc-copy-path-{hid}");
            let told = "Copied binary path.";
            let copy = copy_button(id, "Copy path", path.clone(), told, palette, cx);
            let badges = [
                props
                    .is_custom_bin
                    .then(|| status_badge("Custom", palette.accent_surface, palette.accent_text)),
                cfg_badge.map(|env| status_badge(env, palette.row_selected, secondary)),
            ];
            let shown = well_text(path, muted, mono);
            let shown = h_flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .gap(px(6.0))
                .child(shown);
            col.child(
                well(palette)
                    .child(shown.children(badges.into_iter().flatten()))
                    .child(copy),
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
                    .child(error_text(issue, palette).flex_1().min_w_0()),
            )
        })
        .when_some(props.inline_signin_cmd, |col, cmd| {
            let id = format!("hc-inline-copy-signin-{hid}");
            let told = "Copied sign-in command.";
            let copy = copy_button(id, "Copy", cmd.clone(), told, palette, cx);
            let run_hid = hid.clone();
            let run = action_button(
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
            );
            let buttons = h_flex().items_center().gap(px(6.0)).flex_shrink_0();
            col.child(
                well(palette)
                    .child(well_text(cmd, secondary, mono))
                    .child(buttons.child(run).child(copy)),
            )
        })
        .when_some(props.inline_install_cmd, |col, cmd| {
            let id = format!("hc-inline-copy-install-{hid}");
            let told = "Copied install command.";
            let copy = copy_button(id, "Copy", cmd.clone(), told, palette, cx);
            col.child(well(palette).child(well_text(cmd, muted, mono)).child(copy))
        })
        .into_any_element()
}

fn well(palette: SagePalette) -> Div {
    h_flex()
        .px(px(10.0))
        .py(px(6.0))
        .rounded(px(7.0))
        .bg(palette.well())
        .border_1()
        .border_color(palette.hairline)
        .items_center()
        .justify_between()
        .gap_2()
}

fn well_text(text: String, color: Hsla, mono: &SharedString) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .text_size(px(11.5))
        .font_family(mono.clone())
        .text_color(color)
        .truncate()
        .child(text)
}

//! Tailscale Serve 10-minute pairing modal panel (`M2b`).

use gpui::{
    AnyElement, Context, IntoElement, ParentElement, Styled, div, prelude::FluentBuilder, px,
};
use gpui_component::{IconName, StyledExt as _, h_flex, v_flex};

use super::host_form::labeled_input;
use crate::settings::{SettingsView, ui};
use sage_gpui_core::loading::busy_button;
use sage_gpui_core::theme::{SagePalette, ui_px};

pub(super) fn render_pairing_panel(
    view: &SettingsView,
    p: SagePalette,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let pf = &view.remote_hosts.pair_form;
    let subtitle = if pf.peer_name.is_empty() {
        "Enter the address and the code that the other host shows in Settings > Remote Hosts > This Device. Without the app there, run `sage-host --pair`."
    } else {
        "Get the code on that host in Settings > Remote Hosts > This Device. Without the app there, run `sage-host --pair`."
    };

    ui::linear_card(p)
        .child(
            ui::card_row()
                .gap(px(10.0))
                .child(
                    h_flex()
                        .w_full()
                        .justify_between()
                        .child(
                            v_flex()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .text_size(ui_px(13.5))
                                        .font_semibold()
                                        .text_color(p.text_primary)
                                        .child(if pf.peer_name.is_empty() {
                                            "Pair Tailscale Serve".to_owned()
                                        } else {
                                            format!("Pair Tailscale Serve · {}", pf.peer_name)
                                        }),
                                )
                                .child(
                                    div()
                                        .text_size(ui_px(12.0))
                                        .text_color(p.text_muted)
                                        .child(subtitle),
                                ),
                        )
                        .child(ui::subtle_action_button(
                            "remote-pair-close",
                            "Cancel",
                            p,
                            cx.listener(|this, _, _, cx| {
                                this.remote_hosts.pair_open = false;
                                cx.notify();
                            }),
                        )),
                )
                .child(labeled_input(
                    "Tailscale Serve URL (wss://)",
                    &pf.wss_url,
                    p,
                ))
                .child(
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .flex_wrap()
                        .gap(px(10.0))
                        .child(div().flex_1().min_w(px(160.0)).child(labeled_input(
                            "Pairing Code (works for 10 minutes)",
                            &pf.pairing_code,
                            p,
                        )))
                        .child(div().flex_1().min_w(px(160.0)).child(labeled_input(
                            "Client Label",
                            &pf.label,
                            p,
                        ))),
                )
                .when_some(pf.error.clone(), |col, err| {
                    col.child(
                        div()
                            .px(px(10.0))
                            .py(px(6.0))
                            .rounded(px(6.0))
                            .bg(p.danger_surface)
                            .text_size(ui_px(12.0))
                            .text_color(p.danger)
                            .child(err),
                    )
                })
                .child(
                    h_flex()
                        .w_full()
                        .justify_end()
                        .gap(px(6.0))
                        .child(ui::subtle_action_button(
                            "remote-pair-cancel",
                            "Cancel",
                            p,
                            cx.listener(|this, _, _, cx| {
                                this.remote_hosts.pair_open = false;
                                cx.notify();
                            }),
                        ))
                        .child(if pf.submitting {
                            busy_button("remote-pair-submit", "Pairing…", p)
                        } else {
                            ui::action_button(
                                "remote-pair-submit",
                                "Pair Host",
                                IconName::Check,
                                false,
                                p,
                                cx.listener(|this, _, _, cx| this.submit_tailscale_pairing(cx)),
                            )
                        }),
                ),
        )
        .into_any_element()
}

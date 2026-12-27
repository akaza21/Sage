//! Add / Edit Host form UI (`M2b`).

use gpui::{
    AnyElement, Context, Entity, IntoElement, ParentElement, Styled, div, prelude::FluentBuilder,
    px,
};
use gpui_component::input::{Input, InputState};
use gpui_component::{IconName, Sizable as _, StyledExt as _, h_flex, v_flex};

use super::format::ACCESS_MODE_CHOICES;
use crate::settings::{SettingsView, ui};
use crate::theme::{SagePalette, ui_px};

pub(super) fn render_host_form(
    view: &SettingsView,
    p: SagePalette,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let f = &view.remote_hosts.form;
    let title = if f.editing_host_id.is_some() {
        "Edit Remote Host"
    } else {
        "Add Remote Host"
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
                            div()
                                .text_size(ui_px(13.5))
                                .font_semibold()
                                .text_color(p.text_primary)
                                .child(title),
                        )
                        .child(super::accessible_subtle_button(
                            "remote-host-form-close",
                            "Cancel",
                            "Close form",
                            p,
                            cx.listener(|this, _, _, cx| {
                                this.remote_hosts.form_open = false;
                                cx.notify();
                            }),
                        )),
                )
                .child(labeled_input("Display Name", &f.display_name, p))
                .child(labeled_input("SSH Host / Alias", &f.ssh_host, p))
                .child(
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .flex_wrap()
                        .gap(px(10.0))
                        .child(div().flex_1().min_w(px(140.0)).child(labeled_input(
                            "User",
                            &f.ssh_user,
                            p,
                        )))
                        .child(
                            div()
                                .w(px(110.0))
                                .child(labeled_input("Port", &f.ssh_port, p)),
                        ),
                )
                .child(
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .flex_wrap()
                        .gap(px(10.0))
                        .child(div().flex_1().min_w(px(180.0)).child(labeled_input(
                            "IdentityFile",
                            &f.identity_file,
                            p,
                        )))
                        .child(div().flex_1().min_w(px(180.0)).child(labeled_input(
                            "ProxyJump",
                            &f.proxy_jump,
                            p,
                        ))),
                )
                .child(
                    div()
                        .text_size(ui_px(11.5))
                        .text_color(p.text_muted)
                        .child("Uses SSH agent or IdentityFile key authentication and known_hosts (no interactive password prompts)."),
                )
                .child(
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .flex_wrap()
                        .justify_between()
                        .gap(px(10.0))
                        .child(
                            h_flex()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .text_size(ui_px(12.0))
                                        .text_color(p.text_secondary)
                                        .child("Connect timeout"),
                                )
                                .child(ui::segmented_bar(p).children(
                                    [(15u16, "15s"), (60u16, "60s SSO")].into_iter().map(
                                        |(secs, lbl)| {
                                            ui::segment_pill(
                                                format!("remote-form-timeout-{secs}"),
                                                lbl,
                                                None,
                                                f.connect_timeout_secs == secs,
                                                ui::SegmentSize::Compact,
                                                p,
                                                cx.listener(move |this, _, _, cx| {
                                                    this.remote_hosts.form.connect_timeout_secs =
                                                        secs;
                                                    cx.notify();
                                                }),
                                            )
                                        },
                                    ),
                                )),
                        )
                        .child(
                            h_flex()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .text_size(ui_px(12.0))
                                        .text_color(p.text_secondary)
                                        .child("Auto-connect on launch"),
                                )
                                .child(ui::switch_control(
                                    "remote-form-autoconnect",
                                    "Auto-connect on launch",
                                    f.auto_connect,
                                    p,
                                    cx.listener(|this, _, _, cx| {
                                        this.remote_hosts.form.auto_connect =
                                            !this.remote_hosts.form.auto_connect;
                                        cx.notify();
                                    }),
                                )),
                        ),
                )
                .child(
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .flex_wrap()
                        .gap(px(8.0))
                        .child(
                            div()
                                .text_size(ui_px(12.0))
                                .text_color(p.text_secondary)
                                .child("Max access mode"),
                        )
                        .child(
                            ui::segmented_bar(p).children(ACCESS_MODE_CHOICES.iter().map(
                                |&(m, lbl)| {
                                    ui::segment_pill(
                                        format!("remote-form-mode-{lbl}"),
                                        lbl,
                                        None,
                                        f.max_access_mode == m,
                                        ui::SegmentSize::Compact,
                                        p,
                                        cx.listener(move |this, _, _, cx| {
                                            this.remote_hosts.form.max_access_mode = m;
                                            cx.notify();
                                        }),
                                    )
                                },
                            )),
                        ),
                )
                .when_some(f.form_error.clone(), |col, err| {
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
                .when(f.testing, |col| {
                    col.child(
                        div()
                            .px(px(10.0))
                            .py(px(6.0))
                            .rounded(px(6.0))
                            .bg(p.accent_surface)
                            .text_size(ui_px(12.0))
                            .text_color(p.accent_text)
                            .child("Testing SSH connection and daemon handshake…"),
                    )
                })
                .when_some(f.test_result.clone(), |col, res| {
                    let (bg, fg, msg) = match res {
                        Ok(ok) => (
                            p.success.opacity(0.14),
                            p.success,
                            format!("Connection OK: {ok}"),
                        ),
                        Err(err) => (p.danger_surface, p.danger, format!("Test failed: {err}")),
                    };
                    col.child(
                        div()
                            .px(px(10.0))
                            .py(px(6.0))
                            .rounded(px(6.0))
                            .bg(bg)
                            .text_size(ui_px(12.0))
                            .text_color(fg)
                            .child(msg),
                    )
                })
                .child(
                    h_flex()
                        .w_full()
                        .flex_wrap()
                        .justify_between()
                        .gap(px(8.0))
                        .child(ui::action_button(
                            "remote-form-test",
                            if f.testing {
                                "Testing…"
                            } else {
                                "Test Connection"
                            },
                            IconName::RefreshCw,
                            f.testing,
                            p,
                            cx.listener(|this, _, _, cx| this.test_remote_host_form(cx)),
                        ))
                        .child(
                            h_flex()
                                .gap(px(6.0))
                                .child(super::accessible_subtle_button(
                                    "remote-form-cancel",
                                    "Cancel",
                                    "Cancel",
                                    p,
                                    cx.listener(|this, _, _, cx| {
                                        this.remote_hosts.form_open = false;
                                        cx.notify();
                                    }),
                                ))
                                .child(ui::action_button(
                                    "remote-form-save",
                                    "Save",
                                    IconName::Check,
                                    false,
                                    p,
                                    cx.listener(|this, _, _, cx| this.save_remote_host_form(cx)),
                                )),
                        ),
                ),
        )
        .into_any_element()
}

pub(super) fn labeled_input(
    label: &'static str,
    entity: &Entity<InputState>,
    p: SagePalette,
) -> AnyElement {
    v_flex()
        .w_full()
        .min_w_0()
        .gap(px(4.0))
        .child(
            div()
                .text_size(ui_px(11.5))
                .font_medium()
                .text_color(p.text_secondary)
                .child(label),
        )
        .child(
            div()
                .w_full()
                .min_w_0()
                .px(px(8.0))
                .py(px(4.0))
                .rounded(px(7.0))
                .bg(p.input_bg)
                .border_1()
                .border_color(p.hairline_strong)
                .child(Input::new(entity).small().appearance(false).bordered(false)),
        )
        .into_any_element()
}

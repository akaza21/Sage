//! Route priority chips, access/idle policy row, daemon controls, and status drawer (`M2b`).

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement, SharedString, Styled,
    div, px,
};
use gpui_component::{IconName, StyledExt as _, h_flex};
use sage_host_protocol::rpc::HostStatusResponse;
use sage_workbench_store::{IdleShutdownPolicy, RemoteHostRecord};

use super::format::{ACCESS_MODE_CHOICES, route_priority_and_target};
use crate::settings::{SettingsView, ui};
use crate::theme::{SagePalette, ui_px};

pub(super) fn render_routes_row(
    idx: usize,
    rec: &RemoteHostRecord,
    p: SagePalette,
    mono: &SharedString,
) -> AnyElement {
    h_flex()
        .w_full()
        .min_w_0()
        .flex_wrap()
        .gap(px(6.0))
        .children(rec.routes.iter().enumerate().map(|(r_idx, route)| {
            let (prio, kind, target) = route_priority_and_target(r_idx, route);
            h_flex()
                .id(SharedString::from(format!(
                    "remote-host-route-{idx}-{r_idx}"
                )))
                .min_w_0()
                .px(px(7.0))
                .py(px(3.0))
                .gap(px(5.0))
                .rounded(px(6.0))
                .bg(p.fill_soft)
                .border_1()
                .border_color(p.hairline)
                .child(
                    div()
                        .text_size(ui_px(10.0))
                        .font_semibold()
                        .text_color(p.accent_text)
                        .child(prio),
                )
                .child(
                    div()
                        .text_size(ui_px(11.0))
                        .text_color(p.text_secondary)
                        .child(kind),
                )
                .child(
                    div()
                        .max_w(px(260.0))
                        .truncate()
                        .font_family(mono.clone())
                        .text_size(ui_px(11.0))
                        .text_color(p.text_primary)
                        .child(target),
                )
        }))
        .into_any_element()
}

pub(super) fn render_policies_row(
    idx: usize,
    rec: &RemoteHostRecord,
    id_mode: String,
    id_policy: String,
    p: SagePalette,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let keep_alive = rec.idle_shutdown_policy == IdleShutdownPolicy::KeepAlive;
    h_flex()
        .w_full()
        .min_w_0()
        .flex_wrap()
        .justify_between()
        .gap(px(10.0))
        .child(
            h_flex()
                .flex_wrap()
                .gap(px(8.0))
                .child(
                    div()
                        .text_size(ui_px(11.5))
                        .text_color(p.text_secondary)
                        .child("Max access"),
                )
                .child(
                    ui::segmented_bar(p).children(ACCESS_MODE_CHOICES.iter().map(|&(m, lbl)| {
                        let host = id_mode.clone();
                        ui::segment_pill(
                            format!("remote-host-mode-{idx}-{lbl}"),
                            lbl,
                            None,
                            rec.max_access_mode == m,
                            ui::SegmentSize::Compact,
                            p,
                            cx.listener(move |this, _, _, cx| {
                                this.update_host_record_field(&host, Some(m), None, cx);
                            }),
                        )
                    })),
                ),
        )
        .child(
            h_flex()
                .gap(px(8.0))
                .child(
                    div()
                        .text_size(ui_px(11.5))
                        .text_color(p.text_secondary)
                        .child(if keep_alive {
                            "Sage keeps running there"
                        } else {
                            "Sage stops there after 30 minutes idle"
                        }),
                )
                .child(ui::switch_control(
                    format!("remote-host-idle-{idx}"),
                    "Keep Sage running there",
                    keep_alive,
                    p,
                    cx.listener(move |this, _, _, cx| {
                        let next = if keep_alive {
                            IdleShutdownPolicy::Exit30m
                        } else {
                            IdleShutdownPolicy::KeepAlive
                        };
                        this.update_host_record_field(&id_policy, None, Some(next), cx);
                    }),
                )),
        )
        .into_any_element()
}

pub(super) fn render_daemon_controls_row(
    idx: usize,
    host_id: &str,
    is_connected: bool,
    busy: bool,
    p: SagePalette,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let (id_status, id_restart, id_stop) =
        (host_id.to_owned(), host_id.to_owned(), host_id.to_owned());
    h_flex()
        .w_full()
        .min_w_0()
        .flex_wrap()
        .justify_between()
        .gap(px(8.0))
        .pt(px(2.0))
        .child(
            div()
                .text_size(ui_px(11.5))
                .text_color(p.text_muted)
                .child("Sage there"),
        )
        .child(
            h_flex()
                .flex_wrap()
                .gap(px(6.0))
                .child(ui::action_button(
                    format!("remote-host-status-{idx}"),
                    "Status",
                    IconName::Info,
                    busy || !is_connected,
                    p,
                    cx.listener(move |this, _, _, cx| {
                        this.query_host_daemon_status(id_status.clone(), cx);
                    }),
                ))
                .child(ui::action_button(
                    format!("remote-host-restart-{idx}"),
                    "Restart",
                    IconName::RefreshCw,
                    busy,
                    p,
                    cx.listener(move |this, _, _, cx| {
                        this.control_host_daemon(id_restart.clone(), true, cx);
                    }),
                ))
                .child(ui::action_button(
                    format!("remote-host-stop-{idx}"),
                    "Stop",
                    IconName::Close,
                    busy || !is_connected,
                    p,
                    cx.listener(move |this, _, _, cx| {
                        this.control_host_daemon(id_stop.clone(), false, cx);
                    }),
                )),
        )
        .into_any_element()
}

pub(super) fn render_status_drawer(
    st: &HostStatusResponse,
    p: SagePalette,
    mono: &SharedString,
) -> AnyElement {
    h_flex()
        .w_full()
        .min_w_0()
        .flex_wrap()
        .gap(px(12.0))
        .p(px(10.0))
        .rounded(px(8.0))
        .bg(p.fill_soft)
        .border_1()
        .border_color(p.hairline)
        .child(ui::meta_kv("Process", st.daemon_pid.to_string(), p, mono))
        .child(ui::meta_kv("Version", st.host_version.clone(), p, mono))
        .child(ui::meta_kv(
            "Running for",
            plain_time(st.uptime_secs),
            p,
            mono,
        ))
        .child(ui::meta_kv(
            "Connected apps",
            st.connected_clients.to_string(),
            p,
            mono,
        ))
        .child(ui::meta_kv(
            "Agents working",
            st.active_turns.to_string(),
            p,
            mono,
        ))
        .child(ui::meta_kv(
            "Open terminals",
            st.active_ptys.to_string(),
            p,
            mono,
        ))
        .child(ui::meta_kv(
            "Stops when idle for",
            plain_time(st.idle_exit_secs),
            p,
            mono,
        ))
        .into_any_element()
}

fn plain_time(secs: u64) -> String {
    match secs {
        0..60 => format!("{secs} s"),
        60..3600 => format!("{} min", secs / 60),
        _ => format!("{} h {} min", secs / 3600, secs % 3600 / 60),
    }
}

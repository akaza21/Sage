//! Access/idle policy row, daemon controls, and status drawer (`M2b`).

use gpui::{
    AnyElement, App, ClickEvent, Context, Div, IntoElement, ParentElement, SharedString, Styled,
    Window, div, px,
};
use gpui_component::{IconName, h_flex};
use sage_host_protocol::rpc::HostStatusResponse;
use sage_remote_transport::session_mux::SessionTraffic;
use sage_workbench_store::{IdleShutdownPolicy, RemoteHostRecord};

use super::format::ACCESS_MODE_CHOICES;
use super::ops_prefs::DaemonControl;
use crate::settings::{SettingsView, ui};
use sage_gpui_core::image_helpers::format_byte_size;
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::ui::{confirm_buttons, words};

pub(super) fn render_policies_row(
    idx: usize,
    rec: &RemoteHostRecord,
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
                        let host = rec.host_id.clone();
                        ui::segment_pill(
                            format!("remote-host-mode-{idx}-{lbl}"),
                            lbl,
                            None,
                            rec.max_access_mode == m,
                            ui::SegmentSize::Compact,
                            p,
                            cx.listener(move |this, _, _, cx| {
                                this.change_saved_host(&host, cx, |rec| rec.max_access_mode = m);
                            }),
                        )
                    })),
                ),
        )
        .child(
            h_flex()
                .flex_wrap()
                .gap(px(16.0))
                .child(render_switch(
                    format!("remote-host-auto-{idx}"),
                    "Connect on launch",
                    rec.auto_connect,
                    p,
                    cx.listener({
                        let host = rec.host_id.clone();
                        move |this, _, _, cx| {
                            this.change_saved_host(&host, cx, |rec| {
                                rec.auto_connect = !rec.auto_connect;
                            });
                        }
                    }),
                ))
                .child(render_switch(
                    format!("remote-host-idle-{idx}"),
                    "Keep running when idle",
                    keep_alive,
                    p,
                    cx.listener({
                        let host = rec.host_id.clone();
                        move |this, _, _, cx| {
                            this.change_saved_host(&host, cx, |rec| {
                                rec.always_on = !keep_alive;
                                rec.idle_shutdown_policy = if keep_alive {
                                    IdleShutdownPolicy::Exit30m
                                } else {
                                    IdleShutdownPolicy::KeepAlive
                                };
                            });
                        }
                    }),
                )),
        )
        .into_any_element()
}

fn render_switch(
    id: String,
    label: &'static str,
    is_on: bool,
    p: SagePalette,
    toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    h_flex()
        .gap(px(8.0))
        .child(words(11.5, p.text_secondary, label))
        .child(ui::switch_control(id, label, is_on, p, toggle))
}

pub(super) fn render_daemon_controls_row(
    view: &SettingsView,
    idx: usize,
    host_id: &str,
    is_connected: bool,
    busy: bool,
    p: SagePalette,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let (id_status, id_restart, id_stop) =
        (host_id.to_owned(), host_id.to_owned(), host_id.to_owned());
    let asked = view.remote_hosts.confirm_stop.as_ref();
    let question = asked
        .filter(|(id, _)| is_connected && id == host_id)
        .map(|(_, question)| question.clone());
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
                .child(question.clone().unwrap_or_else(|| "Sage there".into())),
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
                        this.control_host_daemon(id_restart.clone(), DaemonControl::Restart, cx);
                    }),
                ))
                .child(if question.is_some() {
                    let answer = |stops: bool| {
                        let (view, host_id) = (cx.weak_entity(), id_stop.clone());
                        move |_: &mut Window, cx: &mut App| {
                            let _ = view.update(cx, |view, cx| {
                                view.remote_hosts.confirm_stop = None;
                                if stops {
                                    let stop = DaemonControl::StopAnyway;
                                    view.control_host_daemon(host_id.clone(), stop, cx);
                                }
                                cx.notify();
                            });
                        }
                    };
                    let id = format!("remote-host-stop-anyway-{idx}");
                    confirm_buttons(&id, "Stop Anyway", p, None, answer(false), answer(true))
                        .into_any_element()
                } else {
                    ui::action_button(
                        format!("remote-host-stop-{idx}"),
                        "Stop",
                        IconName::Close,
                        busy || !is_connected,
                        p,
                        cx.listener(move |this, _, _, cx| {
                            this.control_host_daemon(id_stop.clone(), DaemonControl::Stop, cx);
                        }),
                    )
                    .into_any_element()
                }),
        )
        .into_any_element()
}

pub(super) fn render_status_drawer(
    st: &HostStatusResponse,
    traffic: SessionTraffic,
    p: SagePalette,
    mono: &SharedString,
) -> AnyElement {
    let facts = [
        ("Process", st.daemon_pid.to_string()),
        ("Version", st.host_version.clone()),
        ("Running for", plain_time(st.uptime_secs)),
        ("Connected apps", st.connected_clients.to_string()),
        ("Agents working", st.active_turns.to_string()),
        ("Open terminals", st.active_ptys.to_string()),
        ("Stops when idle for", plain_time(st.idle_exit_secs)),
        ("Memory", format_byte_size(st.memory_bytes as usize)),
        (
            "Received",
            format_byte_size(traffic.received_bytes as usize),
        ),
        ("Sent", format_byte_size(traffic.sent_bytes as usize)),
    ];
    h_flex()
        .w_full()
        .flex_wrap()
        .gap_x(px(20.0))
        .gap_y(px(6.0))
        .p(px(10.0))
        .rounded(px(8.0))
        .bg(p.fill_soft)
        .border_1()
        .border_color(p.hairline)
        .children(facts.map(|(label, value)| {
            h_flex()
                .gap(px(6.0))
                .whitespace_nowrap()
                .child(words(12.0, p.text_muted, label))
                .child(words(12.0, p.text_secondary, value).font_family(mono.clone()))
        }))
        .into_any_element()
}

fn plain_time(secs: u64) -> String {
    match secs {
        0..60 => format!("{secs} s"),
        60..3600 => format!("{} min", secs / 60),
        _ => format!("{} h {} min", secs / 3600, secs % 3600 / 60),
    }
}

//! Global defaults & discovery preferences card for `Settings -> Remote Hosts` (`M2b`).

use gpui::{AnyElement, Context, IntoElement, ParentElement};
use sage_workbench_store::{IdleShutdownPolicy, TerminalLocalEchoMode};

use crate::settings::{SettingsView, ui};
use sage_gpui_core::theme::SagePalette;

pub(super) fn render_global_prefs(
    view: &SettingsView,
    p: SagePalette,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let prefs = view.remote_hosts.prefs.clone();
    let all_auto = !view.remote_hosts.hosts.is_empty()
        && view.remote_hosts.hosts.iter().all(|h| h.auto_connect);
    let p_ssh = prefs.clone();
    let p_ts = prefs.clone();
    let p_idle = prefs.clone();
    let p_to = prefs.clone();
    let p_echo = prefs.clone();

    ui::card_section(
        "Defaults & Discovery",
        None,
        ui::linear_card(p)
            .child(ui::setting_row(
                "Auto-connect saved hosts on launch",
                "Automatically connect saved remote hosts when Sage starts.",
                p,
                ui::switch_control(
                    "remote-pref-autoconnect",
                    "Auto-connect saved hosts on launch",
                    all_auto,
                    p,
                    cx.listener(move |this, _, _, cx| this.toggle_all_auto_connect(!all_auto, cx)),
                ),
            ))
            .child(ui::divider(p))
            .child(ui::setting_row(
                "Find hosts in your SSH settings",
                "Lists the names in ~/.ssh/config, ready to import.",
                p,
                ui::switch_control(
                    "remote-pref-ssh-discover",
                    "Find hosts in your SSH settings",
                    prefs.auto_import_ssh_config,
                    p,
                    cx.listener(move |this, _, _, cx| {
                        let mut next = p_ssh.clone();
                        next.auto_import_ssh_config = !next.auto_import_ssh_config;
                        this.save_remote_hosts_prefs(next, cx);
                    }),
                ),
            ))
            .child(ui::divider(p))
            .child(ui::setting_row(
                "Discover Tailscale peers",
                "Lists the hosts that are online in your tailnet.",
                p,
                ui::switch_control(
                    "remote-pref-ts-discover",
                    "Discover Tailscale peers",
                    prefs.auto_discover_tailscale,
                    p,
                    cx.listener(move |this, _, _, cx| {
                        let mut next = p_ts.clone();
                        next.auto_discover_tailscale = !next.auto_discover_tailscale;
                        this.save_remote_hosts_prefs(next, cx);
                    }),
                ),
            ))
            .child(ui::divider(p))
            .child(ui::setting_row(
                "When nothing runs there",
                "Whether Sage on a new remote host stops after 30 minutes idle or keeps running.",
                p,
                ui::segmented_bar(p).children(
                    [
                        (IdleShutdownPolicy::Exit30m, "Stop after 30 min"),
                        (IdleShutdownPolicy::KeepAlive, "Keep running"),
                    ]
                    .into_iter()
                    .map(|(policy, lbl)| {
                        let next_prefs = p_idle.clone();
                        ui::segment_pill(
                            format!("remote-pref-idle-{lbl}"),
                            lbl,
                            None,
                            prefs.default_idle_policy == policy,
                            ui::SegmentSize::Regular,
                            p,
                            cx.listener(move |this, _, _, cx| {
                                let mut next = next_prefs.clone();
                                next.default_idle_policy = policy;
                                this.save_remote_hosts_prefs(next, cx);
                            }),
                        )
                    }),
                ),
            ))
            .child(ui::divider(p))
            .child(ui::setting_row(
                "Default SSH timeout",
                "How long to wait for a new host to answer. Use 60 seconds when it signs you in through a browser.",
                p,
                ui::segmented_bar(p).children(
                    [(15u16, "15s"), (60u16, "60s")]
                        .into_iter()
                        .map(|(secs, lbl)| {
                            let next_prefs = p_to.clone();
                            ui::segment_pill(
                                format!("remote-pref-timeout-{secs}"),
                                lbl,
                                None,
                                prefs.default_connect_timeout_secs == secs,
                                ui::SegmentSize::Regular,
                                p,
                                cx.listener(move |this, _, _, cx| {
                                    let mut next = next_prefs.clone();
                                    next.default_connect_timeout_secs = secs;
                                    this.save_remote_hosts_prefs(next, cx);
                                }),
                            )
                        }),
                ),
            ))
            .child(ui::divider(p))
            .child(ui::setting_row(
                "Remote terminal local echo",
                "Show typed characters immediately in high-latency remote terminals while waiting for host echo. Pauses on password prompts and full-screen apps.",
                p,
                ui::segmented_bar(p).children(
                    [
                        (TerminalLocalEchoMode::Off, "Off"),
                        (TerminalLocalEchoMode::Auto, "Auto (>100 ms)"),
                        (TerminalLocalEchoMode::Always, "Always"),
                    ]
                    .into_iter()
                    .map(|(mode, lbl)| {
                        let next_prefs = p_echo.clone();
                        ui::segment_pill(
                            format!("remote-pref-local-echo-{}", mode.as_str()),
                            lbl,
                            None,
                            prefs.terminal_local_echo == mode,
                            ui::SegmentSize::Regular,
                            p,
                            cx.listener(move |this, _, _, cx| {
                                let mut next = next_prefs.clone();
                                next.terminal_local_echo = mode;
                                this.save_remote_hosts_prefs(next, cx);
                            }),
                        )
                    }),
                ),
            )),
        p,
    )
    .into_any_element()
}

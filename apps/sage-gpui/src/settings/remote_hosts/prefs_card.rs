//! Global defaults & discovery preferences card for `Settings -> Remote Hosts` (`M2b`).

use gpui::{AnyElement, Context, IntoElement, ParentElement};
use sage_workbench_store::IdleShutdownPolicy;

use crate::settings::{SettingsView, ui};
use crate::theme::SagePalette;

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
                "Discover ~/.ssh/config aliases",
                "Scan local SSH configuration blocks for one-click import.",
                p,
                ui::switch_control(
                    "remote-pref-ssh-discover",
                    "Discover ~/.ssh/config aliases",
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
                "Probe tailscale status --json for online tailnet peers.",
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
                "Default idle daemon policy",
                "Whether new remote daemons exit after 30 minutes idle or stay running.",
                p,
                ui::segmented_bar(p).children(
                    [
                        (IdleShutdownPolicy::Exit30m, "30m idle exit"),
                        (IdleShutdownPolicy::KeepAlive, "Keep alive"),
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
                "Connection handshake timeout used for new hosts (use 60s for SSO prompts).",
                p,
                ui::segmented_bar(p).children(
                    [(15u16, "15s"), (60u16, "60s SSO")]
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
            )),
        p,
    )
    .into_any_element()
}

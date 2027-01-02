//! `~/.ssh/config` import list and Tailscale peers discovery UI (`M2b`).

use gpui::{
    AnyElement, Context, IntoElement, ParentElement, SharedString, StatefulInteractiveElement as _,
    Styled, div, prelude::FluentBuilder, px,
};
use gpui_component::{ActiveTheme as _, IconName, StyledExt as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use super::format::{peer_already_added, ssh_host_already_added};
use crate::settings::{SettingsView, ui};
use sage_gpui_core::loading::busy_button;
use sage_gpui_core::theme::{SagePalette, ui_px};

pub(super) fn render_ssh_discovery(
    view: &SettingsView,
    p: SagePalette,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let mono = cx.theme().mono_font_family.clone();
    let enabled = view.remote_hosts.prefs.auto_import_ssh_config;
    let items = &view.remote_hosts.ssh_discovered;

    let card = ui::linear_card(p)
        .when(!enabled, |c| {
            c.child(
                ui::card_row().child(
                    div()
                        .text_size(ui_px(12.5))
                        .text_color(p.text_muted)
                        .child("SSH config discovery is disabled."),
                ),
            )
        })
        .when(enabled && view.remote_hosts.ssh_error.is_some(), |c| {
            let err = view.remote_hosts.ssh_error.clone().unwrap_or_default();
            c.child(
                ui::card_row().child(div().text_size(ui_px(12.5)).text_color(p.danger).child(err)),
            )
        })
        .when(
            enabled && view.remote_hosts.ssh_error.is_none() && items.is_empty(),
            |c| {
                c.child(
                    ui::card_row().child(
                        div()
                            .text_size(ui_px(12.5))
                            .text_color(p.text_muted)
                            .child("No hosts found in ~/.ssh/config."),
                    ),
                )
            },
        )
        .when(enabled && !items.is_empty(), |mut c| {
            for (idx, ssh) in items.iter().enumerate() {
                if idx > 0 {
                    c = c.child(ui::divider(p));
                }
                let added = ssh_host_already_added(&view.remote_hosts.hosts, ssh);
                let target_str = format!(
                    "{}{}{}",
                    ssh.target
                        .user
                        .as_deref()
                        .map(|u| format!("{u}@"))
                        .unwrap_or_default(),
                    ssh.target.host,
                    ssh.target
                        .port
                        .map(|pt| format!(":{pt}"))
                        .unwrap_or_default(),
                );
                let ssh_clone = ssh.clone();
                c = c.child(
                    ui::card_row().child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .flex_wrap()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                v_flex()
                                    .min_w_0()
                                    .gap(px(2.0))
                                    .child(
                                        div()
                                            .text_size(ui_px(13.0))
                                            .font_medium()
                                            .text_color(p.text_primary)
                                            .child(ssh.alias.clone()),
                                    )
                                    .child(
                                        div()
                                            .font_family(mono.clone())
                                            .text_size(ui_px(11.5))
                                            .text_color(p.text_muted)
                                            .child(target_str),
                                    ),
                            )
                            .child(if added {
                                ui::status_badge("Added", p.success.opacity(0.14), p.success)
                                    .into_any_element()
                            } else {
                                ui::action_button(
                                    format!("remote-ssh-import-{idx}"),
                                    "Import",
                                    IconName::Plus,
                                    false,
                                    p,
                                    cx.listener(move |this, _, _, cx| {
                                        this.import_ssh_host(ssh_clone.clone(), cx)
                                    }),
                                )
                                .aria_label(format!("Import {}", ssh.alias))
                                .into_any_element()
                            }),
                    ),
                );
            }
            c
        });

    v_flex()
        .w_full()
        .min_w_0()
        .gap(px(8.0))
        .child(ui::subsection_header_with_right(
            "Hosts in Your SSH Settings",
            Some(SharedString::from("Found in ~/.ssh/config")),
            ui::action_button(
                "remote-ssh-rescan",
                "Scan",
                IconName::RefreshCw,
                false,
                p,
                cx.listener(|this, _, _, cx| this.refresh_ssh_config_discovery(cx)),
            ),
            p,
        ))
        .child(card)
        .into_any_element()
}

pub(super) fn render_tailscale_discovery(
    view: &SettingsView,
    p: SagePalette,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let mono = cx.theme().mono_font_family.clone();
    let enabled = view.remote_hosts.prefs.auto_discover_tailscale;
    let status = view.remote_hosts.tailscale.as_ref();
    let backend_pill = status.map(|st| {
        let running = st.backend_state.eq_ignore_ascii_case("Running");
        let label = st
            .tailnet_name
            .as_deref()
            .filter(|n| !n.is_empty())
            .map(|n| format!("{} · {}", st.backend_state, n))
            .unwrap_or_else(|| st.backend_state.clone());
        ui::status_badge(
            label,
            if running {
                p.success.opacity(0.14)
            } else {
                p.warning.opacity(0.14)
            },
            if running { p.success } else { p.warning },
        )
    });

    let card = ui::linear_card(p)
        .when(!enabled, |c| {
            c.child(
                ui::card_row().child(
                    div()
                        .text_size(ui_px(12.5))
                        .text_color(p.text_muted)
                        .child("Tailscale peer discovery is disabled."),
                ),
            )
        })
        .when(
            enabled && view.remote_hosts.tailscale_error.is_some(),
            |c| {
                let err = view
                    .remote_hosts
                    .tailscale_error
                    .clone()
                    .unwrap_or_default();
                c.child(
                    ui::card_row().child(
                        div()
                            .text_size(ui_px(12.5))
                            .text_color(p.text_muted)
                            .child(err),
                    ),
                )
            },
        )
        .when(
            enabled && view.remote_hosts.tailscale_error.is_none() && status.is_some(),
            |mut c| {
                let st = status.expect("checked is_some");
                if st.peers.is_empty() {
                    c = c.child(
                        ui::card_row().child(
                            div()
                                .text_size(ui_px(12.5))
                                .text_color(p.text_muted)
                                .child("No Tailscale peers found."),
                        ),
                    );
                }
                for (idx, peer) in st.peers.iter().enumerate() {
                    if idx > 0 {
                        c = c.child(ui::divider(p));
                    }
                    let dns = peer.dns_name.trim_end_matches('.').to_owned();
                    let default_wss = if dns.is_empty() {
                        String::new()
                    } else {
                        format!("wss://{dns}/ws")
                    };
                    let added = peer_already_added(&view.remote_hosts.hosts, peer);
                    let peer_ssh = peer.clone();
                    let peer_name = peer.host_name.clone();
                    c = c.child(
                        ui::card_row().child(
                            h_flex()
                                .w_full()
                                .min_w_0()
                                .flex_wrap()
                                .justify_between()
                                .gap(px(8.0))
                                .child(
                                    v_flex()
                                        .min_w_0()
                                        .gap(px(2.0))
                                        .child(
                                            h_flex()
                                                .gap(px(6.0))
                                                .child(
                                                    div()
                                                        .text_size(ui_px(13.0))
                                                        .font_medium()
                                                        .text_color(p.text_primary)
                                                        .child(peer.host_name.clone()),
                                                )
                                                .child(ui::status_badge(
                                                    if peer.online { "Online" } else { "Offline" },
                                                    if peer.online {
                                                        p.success.opacity(0.14)
                                                    } else {
                                                        p.fill_soft
                                                    },
                                                    if peer.online {
                                                        p.success
                                                    } else {
                                                        p.text_muted
                                                    },
                                                ))
                                                .when(added, |row| {
                                                    row.child(ui::status_badge(
                                                        "Added",
                                                        p.accent_surface,
                                                        p.accent_text,
                                                    ))
                                                }),
                                        )
                                        .child(
                                            div()
                                                .font_family(mono.clone())
                                                .text_size(ui_px(11.5))
                                                .text_color(p.text_muted)
                                                .child(if dns.is_empty() {
                                                    peer.tailscale_ips.join(", ")
                                                } else {
                                                    dns
                                                }),
                                        ),
                                )
                                .child(
                                    h_flex()
                                        .flex_wrap()
                                        .gap(px(6.0))
                                        .child(super::accessible_subtle_button(
                                            format!("remote-ts-ssh-{idx}"),
                                            "Add SSH",
                                            format!("Add SSH {}", peer.host_name),
                                            p,
                                            cx.listener(move |this, _, window, cx| {
                                                this.remote_hosts
                                                    .open_tailscale_ssh_form(&peer_ssh, window, cx);
                                                this.show_remote_form(cx);
                                            }),
                                        ))
                                        .child(
                                            ui::action_button(
                                                format!("remote-ts-pair-{idx}"),
                                                "Pair Tailscale Serve",
                                                AssetIcon::Cpu,
                                                false,
                                                p,
                                                cx.listener(move |this, _, window, cx| {
                                                    this.remote_hosts.open_pairing_modal(
                                                        peer_name.clone(),
                                                        default_wss.clone(),
                                                        window,
                                                        cx,
                                                    );
                                                    this.show_remote_form(cx);
                                                }),
                                            )
                                            .aria_label(format!(
                                                "Pair Tailscale Serve {}",
                                                peer.host_name
                                            )),
                                        ),
                                ),
                        ),
                    );
                }
                c
            },
        );

    v_flex()
        .w_full()
        .min_w_0()
        .gap(px(8.0))
        .child(ui::subsection_header_with_right(
            "Tailscale Peers",
            None,
            h_flex().gap(px(8.0)).children(backend_pill).child({
                if view.remote_hosts.tailscale_loading {
                    busy_button("remote-ts-refresh", "Refreshing…", p)
                } else {
                    ui::action_button(
                        "remote-ts-refresh",
                        "Refresh Peers",
                        IconName::RefreshCw,
                        false,
                        p,
                        cx.listener(|this, _, _, cx| this.refresh_tailscale_discovery(cx)),
                    )
                }
            }),
            p,
        ))
        .child(card)
        .into_any_element()
}

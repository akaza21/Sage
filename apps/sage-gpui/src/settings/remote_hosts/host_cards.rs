//! Configured Remote Hosts cards list (`M2b`).

use gpui::{
    AnyElement, Context, IntoElement, ParentElement, SharedString, StatefulInteractiveElement as _,
    Styled, div, prelude::FluentBuilder, px,
};
use gpui_component::{ActiveTheme as _, IconName, StyledExt as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_host_protocol::id::{HostId, HostInstanceId};
use sage_host_protocol::route::{HostConnectError, HostConnectionState};
use sage_workbench_store::RemoteHostRecord;

use super::format::{is_auth_expired, os_arch_label, short_fingerprint_label};
use super::host_card_rows::{
    render_daemon_controls_row, render_policies_row, render_status_drawer,
};
use super::host_connection::{render_routes_row, render_trouble};
use super::host_form::test_result_line;
use crate::settings::{SettingsView, ui};
use crate::theme::{SagePalette, ui_px};
use crate::ui::ComputerStatus;

pub(super) fn render_configured_hosts(
    view: &SettingsView,
    p: SagePalette,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let hosts = &view.remote_hosts.hosts;
    let body: AnyElement = if hosts.is_empty() {
        ui::linear_card(p)
            .child(
                ui::card_row().child(
                    div()
                        .text_size(ui_px(12.5))
                        .text_color(p.text_muted)
                        .child("No remote hosts saved yet. Add one or import one below."),
                ),
            )
            .into_any_element()
    } else {
        v_flex()
            .w_full()
            .min_w_0()
            .gap(px(10.0))
            .children(
                hosts
                    .iter()
                    .enumerate()
                    .map(|(i, rec)| render_host_card(i, rec, view, p, cx)),
            )
            .into_any_element()
    };

    v_flex()
        .w_full()
        .min_w_0()
        .gap(px(8.0))
        .child(ui::subsection_header_with_right(
            "Hosts",
            Some(SharedString::from(format!("{} saved", hosts.len()))),
            ui::action_button(
                "remote-hosts-add-btn",
                "Add Host",
                IconName::Plus,
                false,
                p,
                cx.listener(|this, _, window, cx| {
                    this.remote_hosts.open_add_form(window, cx);
                    this.show_remote_form(cx);
                }),
            ),
            p,
        ))
        .child(body)
        .into_any_element()
}

fn render_host_card(
    idx: usize,
    rec: &RemoteHostRecord,
    view: &SettingsView,
    p: SagePalette,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let mono = cx.theme().mono_font_family.clone();
    let state = view
        .remote_hosts
        .states
        .get(&rec.host_id)
        .cloned()
        .unwrap_or(HostConnectionState::Disconnected);
    let is_connected = matches!(state, HostConnectionState::Connected { .. });
    let has_session = is_connected || matches!(state, HostConnectionState::Reconnecting { .. });
    let mut status = ComputerStatus::of(&state, &p);
    if let Ok(iid) = HostInstanceId::parse(&rec.host_id) {
        let connection = status.words.clone();
        status = status.warning_of_load(view.state.read(cx), HostId::Remote(iid), &p);
        if status.has_warning {
            status.words = format!("{connection} · {}", status.words);
        }
    }
    let busy = view.remote_hosts.busy_host_ids.contains(&rec.host_id)
        || (status.is_connecting && !has_session);
    let confirming = view.remote_hosts.confirm_remove_id.as_deref() == Some(&rec.host_id);
    let fingerprint = short_fingerprint_label(rec);
    let os_arch = os_arch_label(rec);

    let (connect_words, connect_icon) = match &state {
        _ if has_session => ("Disconnect", AssetIcon::X),
        HostConnectionState::Failed { .. } => ("Retry", AssetIcon::RefreshCw),
        _ => ("Connect", AssetIcon::Cpu),
    };
    let id_connect = rec.host_id.clone();
    let id_stop = matches!(
        state,
        HostConnectionState::Failed {
            error: HostConnectError::HelperInTheWay(_)
        }
    )
    .then(|| rec.host_id.clone())
    .filter(|id| view.state.read(cx).is_connecting_by_itself(id));
    let rec_test = rec.clone();
    let rec_edit = rec.clone();
    let rec_repair = rec.clone();
    let id_remove = rec.host_id.clone();
    let id_remove_confirm = rec.host_id.clone();

    let app_state = view.state.read(cx);
    let status_drawer = view
        .remote_hosts
        .status_panel
        .as_ref()
        .filter(|(id, _)| id == &rec.host_id)
        .map(|(_, st)| {
            let traffic = app_state.runtime.remote_host_traffic(&rec.host_id);
            render_status_drawer(st, traffic, p, &mono)
        });
    let tested = view.remote_hosts.tested.as_ref();
    let tested =
        tested.filter(|(id, result)| *id == rec.host_id && (result.is_ok() || !is_connected));
    let tries_again = app_state.hosts.keeps_trying(&rec.host_id);
    let trouble = render_trouble(idx, rec, &state, tries_again, p, cx);

    ui::linear_card(p)
        .child(
            ui::card_row()
                .gap(px(10.0))
                .child(
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .flex_wrap()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            h_flex()
                                .min_w_0()
                                .flex_wrap()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .text_size(ui_px(13.5))
                                        .font_semibold()
                                        .text_color(p.text_primary)
                                        .child(rec.display_name.clone()),
                                )
                                .when_some(fingerprint, |row, fp| {
                                    row.child(
                                        div()
                                            .px(px(6.0))
                                            .py(px(1.5))
                                            .rounded(px(5.0))
                                            .bg(p.fill_soft)
                                            .font_family(mono.clone())
                                            .text_size(ui_px(10.5))
                                            .text_color(p.text_secondary)
                                            .child(fp),
                                    )
                                })
                                .when_some(os_arch, |row, oa| {
                                    row.child(ui::status_badge(oa, p.fill_soft, p.text_secondary))
                                })
                                .child(
                                    status.mark(format!("remote-host-status-mark-{}", rec.host_id)),
                                )
                                .child(
                                    div()
                                        .text_size(ui_px(11.5))
                                        .text_color(p.text_secondary)
                                        .child(status.words),
                                ),
                        )
                        .child(
                            h_flex()
                                .flex_wrap()
                                .gap(px(6.0))
                                .when(is_auth_expired(&state), |row| {
                                    row.child(
                                        ui::action_button(
                                            format!("remote-host-repair-{idx}"),
                                            "Re-pair",
                                            IconName::RefreshCw,
                                            busy,
                                            p,
                                            cx.listener(move |this, _, window, cx| {
                                                this.open_repair_for_host(&rec_repair, window, cx);
                                            }),
                                        )
                                        .aria_label(format!("Re-pair {}", rec.display_name)),
                                    )
                                })
                                .child(
                                    ui::action_button(
                                        format!("remote-host-conn-{idx}"),
                                        connect_words,
                                        connect_icon,
                                        busy,
                                        p,
                                        cx.listener(move |this, _, _, cx| {
                                            this.connect_or_disconnect_host(
                                                id_connect.clone(),
                                                !has_session,
                                                cx,
                                            );
                                        }),
                                    )
                                    .aria_label(format!("{connect_words} {}", rec.display_name)),
                                )
                                .when_some(id_stop, |row, id| {
                                    row.child(super::accessible_subtle_button(
                                        format!("remote-host-stop-trying-{idx}"),
                                        "Stop Trying",
                                        format!("Stop trying to connect to {}", rec.display_name),
                                        p,
                                        cx.listener(move |this, _, _, cx| {
                                            this.connect_or_disconnect_host(id.clone(), false, cx);
                                        }),
                                    ))
                                })
                                .child(super::accessible_subtle_button(
                                    format!("remote-host-test-{idx}"),
                                    "Test",
                                    format!("Test {}", rec.display_name),
                                    p,
                                    cx.listener(move |this, _, _, cx| {
                                        this.test_saved_host(rec_test.clone(), cx);
                                    }),
                                ))
                                .child(super::accessible_subtle_button(
                                    format!("remote-host-edit-{idx}"),
                                    "Edit",
                                    format!("Edit {}", rec.display_name),
                                    p,
                                    cx.listener(move |this, _, window, cx| {
                                        this.remote_hosts.open_edit_form(&rec_edit, window, cx);
                                        this.show_remote_form(cx);
                                    }),
                                ))
                                .child(if confirming {
                                    h_flex()
                                        .gap(px(4.0))
                                        .child(
                                            ui::action_button(
                                                format!("remote-host-rm-ok-{idx}"),
                                                "Confirm Remove",
                                                AssetIcon::Trash,
                                                false,
                                                p,
                                                cx.listener(move |this, _, _, cx| {
                                                    this.remove_saved_host(
                                                        id_remove_confirm.clone(),
                                                        cx,
                                                    );
                                                }),
                                            )
                                            .aria_label(format!(
                                                "Confirm Remove {}",
                                                rec.display_name
                                            )),
                                        )
                                        .child(super::accessible_subtle_button(
                                            format!("remote-host-rm-cancel-{idx}"),
                                            "Cancel",
                                            format!("Cancel remove {}", rec.display_name),
                                            p,
                                            cx.listener(|this, _, _, cx| {
                                                this.remote_hosts.confirm_remove_id = None;
                                                cx.notify();
                                            }),
                                        ))
                                        .into_any_element()
                                } else {
                                    super::accessible_subtle_button(
                                        format!("remote-host-rm-{idx}"),
                                        "Remove",
                                        format!("Remove {}", rec.display_name),
                                        p,
                                        cx.listener(move |this, _, _, cx| {
                                            this.remote_hosts.confirm_remove_id =
                                                Some(id_remove.clone());
                                            cx.notify();
                                        }),
                                    )
                                    .into_any_element()
                                }),
                        ),
                )
                .children(trouble)
                .children(tested.map(|(_, result)| test_result_line(result, p)))
                .child(render_routes_row(idx, rec, &state, p, &mono, cx))
                .child(render_policies_row(idx, rec, p, cx))
                .child(render_daemon_controls_row(
                    view,
                    idx,
                    &rec.host_id,
                    is_connected,
                    busy,
                    p,
                    cx,
                ))
                .when_some(status_drawer, |col, drawer| col.child(drawer)),
        )
        .into_any_element()
}

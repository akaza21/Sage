//! Composer footer Device picker (`Run thread on`) and shared footer-popover header helper.

use gpui::{
    AnyElement, Entity, FontWeight, Hsla, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _,
    px,
};
use gpui_component::{Icon, IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_host_protocol::id::{HostId, HostInstanceId};
use sage_host_protocol::route::HostConnectionState;
use sage_workbench_store::{DevicePreferences, RemoteHostOsKind};

use super::ComposerView;
use crate::popover::popover_surface;
use crate::state::{SettingsSection, WorkbenchState};
use crate::theme::SagePalette;

fn os_platform_label() -> &'static str {
    if cfg!(target_os = "windows") {
        "Windows"
    } else if cfg!(target_os = "macos") {
        "macOS"
    } else {
        "Linux"
    }
}

pub(super) fn popover_header(
    title: &'static str,
    close_id: String,
    palette: &SagePalette,
    composer: &Entity<ComposerView>,
) -> impl IntoElement {
    let close_c = composer.clone();
    let hover = palette.row_hover;
    h_flex()
        .h(px(30.0))
        .pl(px(8.0))
        .pr(px(2.0))
        .items_center()
        .justify_between()
        .child(
            div()
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(palette.text_muted)
                .child(title),
        )
        .child(
            h_flex()
                .id(SharedString::from(close_id))
                .size(px(24.0))
                .rounded(px(6.0))
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .on_click(move |_, win, cx| {
                    close_c.update(cx, |c, cx| c.close_popover(win, cx));
                })
                .child(
                    Icon::new(IconName::Close)
                        .size(px(12.0))
                        .text_color(palette.text_muted),
                ),
        )
}

fn host_state_meta(
    snap: &WorkbenchState,
    host_id: &HostId,
    os_kind: Option<RemoteHostOsKind>,
    palette: &SagePalette,
) -> (String, Hsla) {
    let os = match os_kind {
        Some(RemoteHostOsKind::MacOs) => "macOS",
        Some(RemoteHostOsKind::Windows) => "Windows",
        Some(RemoteHostOsKind::Linux) | None => "Linux",
    };
    let (status, dot) = match snap.host_connection_state(host_id) {
        Some(HostConnectionState::Connected {
            rtt_ms: Some(ms), ..
        }) => (format!("Connected · {ms} ms"), palette.success),
        Some(HostConnectionState::Connected { rtt_ms: None, .. }) => {
            ("Connected".to_owned(), palette.success)
        }
        Some(
            HostConnectionState::Connecting { .. }
            | HostConnectionState::Bootstrapping { .. }
            | HostConnectionState::Authenticating
            | HostConnectionState::Reconnecting { .. },
        ) => ("Connecting…".to_owned(), palette.warning),
        Some(HostConnectionState::Failed { .. }) => ("Error".to_owned(), palette.danger),
        Some(HostConnectionState::Disconnected) | None => {
            ("Offline · cached".to_owned(), palette.text_dim)
        }
    };
    (format!("{os} · {status}"), dot)
}

pub(super) fn render_device_popover(
    workbench: &WorkbenchState,
    prefs: &DevicePreferences,
    slot_tag: &str,
    palette: &SagePalette,
    state: &Entity<WorkbenchState>,
    composer: &Entity<ComposerView>,
) -> AnyElement {
    let snap = workbench;
    let active_host = snap.active_host_id();
    let local_name = prefs.local_device_name.clone();
    let local_sub = format!("This computer · {}", os_platform_label());
    let remote_rows: Vec<(Option<HostId>, String, String, String, Hsla)> = snap
        .hosts
        .records
        .iter()
        .map(|rec| {
            if let Ok(iid) = HostInstanceId::parse(&rec.host_id) {
                let hid = HostId::Remote(iid);
                let (sub, dot) = host_state_meta(snap, &hid, rec.os_kind, palette);
                (
                    Some(hid),
                    rec.host_id.clone(),
                    rec.display_name.clone(),
                    sub,
                    dot,
                )
            } else {
                let sub = "Pending · click to connect".to_owned();
                (
                    None,
                    rec.host_id.clone(),
                    rec.display_name.clone(),
                    sub,
                    palette.text_dim,
                )
            }
        })
        .collect();
    let (local_c, local_st) = (composer.clone(), state.clone());
    let (rename_c, rename_st) = (composer.clone(), state.clone());
    let (add_c, add_st) = (composer.clone(), state.clone());
    let (mgr_c, mgr_st) = (composer.clone(), state.clone());

    let mut pop = popover_surface(palette)
        .w(px(286.0))
        .max_w_full()
        .gap(px(2.0))
        .child(popover_header(
            "Run thread on",
            format!("dev-close-{slot_tag}"),
            palette,
            composer,
        ))
        .child(
            crate::popover::popover_menu_row_shell(
                SharedString::from(format!("dev-local-{slot_tag}")),
                palette,
            )
            .h(px(40.0))
            .when(active_host.is_local(), |row| row.bg(palette.row_selected))
            .on_click(move |_, win, cx| {
                local_c.update(cx, |c, cx| c.close_popover(win, cx));
                local_st.update(cx, |s, cx| s.switch_host(HostId::Local, cx));
            })
            .child(
                Icon::new(AssetIcon::Laptop)
                    .size(px(15.0))
                    .text_color(palette.text_primary),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(palette.text_primary)
                            .truncate()
                            .child(local_name.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(palette.text_dim)
                            .truncate()
                            .child(local_sub),
                    ),
            )
            .when(active_host.is_local(), |row| {
                row.child(
                    Icon::new(IconName::Check)
                        .size(px(14.0))
                        .text_color(palette.accent),
                )
            }),
        )
        .child(
            div()
                .px(px(8.0))
                .pt(px(6.0))
                .pb(px(2.0))
                .text_size(px(10.5))
                .text_color(palette.text_dim)
                .child("Remote hosts"),
        );

    if remote_rows.is_empty() {
        pop = pop.child(
            div()
                .px(px(8.0))
                .py(px(6.0))
                .text_size(px(11.5))
                .text_color(palette.text_muted)
                .child("No remote hosts saved"),
        );
    } else {
        for (hid, raw_id, name, sub, dot) in remote_rows {
            let (hc, hst) = (composer.clone(), state.clone());
            let selected = hid.is_some_and(|h| active_host == h);
            let click_id = raw_id.clone();
            pop = pop.child(
                crate::popover::popover_menu_row_shell(
                    SharedString::from(format!("dev-remote-{slot_tag}-{raw_id}")),
                    palette,
                )
                .h(px(38.0))
                .when(selected, |row| row.bg(palette.row_selected))
                .on_click(move |_, win, cx| {
                    hc.update(cx, |c, cx| c.close_popover(win, cx));
                    hst.update(cx, |s, cx| {
                        s.select_or_connect_saved_host(click_id.clone(), cx);
                    });
                })
                .child(
                    Icon::new(AssetIcon::Cpu)
                        .size(px(14.0))
                        .text_color(palette.text_muted),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(
                            h_flex()
                                .gap(px(6.0))
                                .items_center()
                                .child(div().size(px(6.0)).rounded(px(3.0)).bg(dot))
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(12.0))
                                        .text_color(palette.text_body)
                                        .child(name),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(10.5))
                                .text_color(palette.text_dim)
                                .truncate()
                                .child(sub),
                        ),
                )
                .when(selected, |row| {
                    row.child(
                        Icon::new(IconName::Check)
                            .size(px(14.0))
                            .text_color(palette.accent),
                    )
                }),
            );
        }
    }

    pop.child(crate::ui::menu_separator(palette))
        .child(
            crate::popover::popover_menu_row_shell(
                SharedString::from(format!("dev-rename-{slot_tag}")),
                palette,
            )
            .on_click(move |_, _, cx| {
                rename_c.update(cx, |c, cx| c.close_popover_silent(cx));
                rename_st.update(cx, |s, cx| {
                    s.open_settings_section(SettingsSection::Appearance, cx);
                });
            })
            .child(
                Icon::new(AssetIcon::Pencil)
                    .size(px(13.0))
                    .text_color(palette.text_muted),
            )
            .child(
                div()
                    .flex_1()
                    .text_size(px(12.0))
                    .text_color(palette.text_body)
                    .child("Rename this device"),
            )
            .child(
                div()
                    .text_size(px(11.0))
                    .text_color(palette.text_dim)
                    .child(local_name),
            ),
        )
        .child(
            crate::popover::popover_menu_row_shell(
                SharedString::from(format!("dev-add-host-{slot_tag}")),
                palette,
            )
            .on_click(move |_, _, cx| {
                add_c.update(cx, |c, cx| c.close_popover_silent(cx));
                add_st.update(cx, |s, cx| s.open_add_remote_host_settings(cx));
            })
            .child(
                Icon::new(IconName::Plus)
                    .size(px(13.0))
                    .text_color(palette.text_muted),
            )
            .child(
                div()
                    .flex_1()
                    .text_size(px(12.0))
                    .text_color(palette.text_body)
                    .child("Add new host…"),
            ),
        )
        .child(
            crate::popover::popover_menu_row_shell(
                SharedString::from(format!("dev-manage-hosts-{slot_tag}")),
                palette,
            )
            .on_click(move |_, _, cx| {
                mgr_c.update(cx, |c, cx| c.close_popover_silent(cx));
                mgr_st.update(cx, |s, cx| {
                    s.open_settings_section(SettingsSection::RemoteHosts, cx);
                });
            })
            .child(
                Icon::new(IconName::Settings)
                    .size(px(13.0))
                    .text_color(palette.text_muted),
            )
            .child(
                div()
                    .flex_1()
                    .text_size(px(12.0))
                    .text_color(palette.text_body)
                    .child("Manage hosts…"),
            ),
        )
        .into_any_element()
}

/// Renders the `@` mention empty prompt when no project is attached, offering a direct
/// `"Choose project"` button instead of `"No matching workspace files."`.
pub(super) fn render_mention_no_project_row(
    slot_tag: &str,
    palette: &SagePalette,
    composer: &Entity<ComposerView>,
) -> AnyElement {
    let pick_c = composer.clone();
    let btn_hover = if palette.is_dark {
        palette.row_selected
    } else {
        palette.row_hover
    };
    h_flex()
        .px(px(10.0))
        .py(px(8.0))
        .gap(px(10.0))
        .items_center()
        .justify_between()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_xs()
                .text_color(palette.text_muted)
                .child("Choose a project to mention files."),
        )
        .child(
            div()
                .id(SharedString::from(format!("mention-pick-proj-{slot_tag}")))
                .flex_shrink_0()
                .h(px(24.0))
                .px(px(9.0))
                .rounded(px(6.0))
                .bg(palette.fill_soft)
                .border_1()
                .border_color(palette.hairline_strong)
                .flex()
                .items_center()
                .cursor_pointer()
                .hover(move |s| s.bg(btn_hover))
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(palette.text_primary)
                .on_click(move |_, win, cx| {
                    pick_c.update(cx, |c, cx| {
                        c.toggle_popover(super::ComposerPopover::Project, win, cx);
                    });
                })
                .child("Choose project"),
        )
        .into_any_element()
}

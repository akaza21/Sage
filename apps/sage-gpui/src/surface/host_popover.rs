//! Shared Surface host-switcher helpers, status badges, and anchored popover card.

use std::rc::Rc;

use gpui::{
    AnyElement, App, Context, Entity, FontWeight, Hsla, InteractiveElement as _, IntoElement,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_host_protocol::id::{HostId, HostInstanceId};
use sage_host_protocol::route::HostConnectionState;

use crate::popover::{
    PopoverDismissRegistry, popover_menu_row_shell, popover_surface, render_anchored_popover,
};
use crate::state::{SettingsSection, WorkbenchState};
use crate::theme::SagePalette;

pub(in crate::surface) fn render_now_host_pill<V: 'static>(
    state: &Entity<WorkbenchState>,
    host_id: HostId,
    device: String,
    popover_open: bool,
    palette: &SagePalette,
    on_toggle: impl Fn(&mut V, bool, &mut Context<V>) + 'static,
    cx: &mut Context<V>,
) -> impl IntoElement {
    let dot_color = host_status_dot_color(state.read(cx), &host_id, palette);
    let host_icon = host_icon_for(&host_id);
    h_flex()
        .id("now-host-switcher")
        .debug_selector(|| "now-host-switcher".to_owned())
        .min_w_0()
        .gap(px(7.0))
        .px(px(8.0))
        .py(px(4.0))
        .rounded(px(7.0))
        .cursor_pointer()
        .hover(|s| s.bg(palette.row_hover))
        .when(popover_open, |s| s.bg(palette.row_selected))
        .items_center()
        .child(Icon::new(host_icon).size(px(14.0)).flex_shrink_0())
        .child(host_status_dot(dot_color))
        .child(div().min_w_0().truncate().child(device))
        .child(
            Icon::new(AssetIcon::ChevronDown)
                .size(px(12.0))
                .flex_shrink_0()
                .text_color(palette.text_muted),
        )
        .on_click(cx.listener(move |this, _, window, cx| {
            let opens = PopoverDismissRegistry::should_open_on_toggle(
                "now-pop-host",
                popover_open,
                window,
                cx,
            );
            on_toggle(this, opens, cx);
            cx.notify();
        }))
}

pub(in crate::surface) fn render_rail_host_popover<V: 'static>(
    state: &Entity<WorkbenchState>,
    popover_open: bool,
    rail_px: f32,
    frame_pad_px: f32,
    set_open: impl Fn(&mut V, bool) + 'static,
    cx: &mut Context<V>,
) -> Option<AnyElement> {
    if !popover_open {
        return None;
    }
    let palette = state.read(cx).palette();
    let anchor = div()
        .absolute()
        .bottom(px(50.0 + frame_pad_px))
        .left(px(rail_px + 4.0));
    Some(render_host_popover_at(
        ("surface-pop-host", "surface-rail-host"),
        anchor,
        state,
        &palette,
        set_open,
        cx,
    ))
}

pub(in crate::surface) fn render_now_host_popover<V: 'static>(
    state: &Entity<WorkbenchState>,
    popover_open: bool,
    palette: &SagePalette,
    set_open: impl Fn(&mut V, bool) + 'static,
    cx: &mut Context<V>,
) -> Option<AnyElement> {
    if !popover_open {
        return None;
    }
    let anchor = div().absolute().top(px(74.0)).right(px(28.0));
    Some(render_host_popover_at(
        ("now-pop-host", "now-host"),
        anchor,
        state,
        palette,
        set_open,
        cx,
    ))
}

fn render_host_popover_at<V: 'static>(
    (pop_id, card_id): (&'static str, &'static str),
    anchor: gpui::Div,
    state: &Entity<WorkbenchState>,
    palette: &SagePalette,
    set_open: impl Fn(&mut V, bool) + 'static,
    cx: &mut Context<V>,
) -> AnyElement {
    let close_fn = Rc::new(set_open);
    let view = cx.weak_entity();
    let close = move |cx: &mut App| {
        view.update(cx, |this, cx| {
            close_fn(this, false);
            cx.notify();
            true
        })
        .unwrap_or(false)
    };
    let close_card = close.clone();
    let on_close = Rc::new(move |cx: &mut App| {
        close_card(cx);
    });
    let card = render_host_switcher_card(card_id, state, on_close, palette, cx);
    render_anchored_popover(pop_id, anchor, card, close, cx)
}

pub(in crate::surface) const fn host_icon_for(host_id: &HostId) -> AssetIcon {
    match host_id {
        HostId::Local => AssetIcon::Laptop,
        HostId::Remote(_) => AssetIcon::Cpu,
    }
}

pub(in crate::surface) fn host_status_dot_color(
    state: &WorkbenchState,
    host_id: &HostId,
    palette: &SagePalette,
) -> Hsla {
    match host_id {
        HostId::Local => palette.success,
        HostId::Remote(_) => match state.host_connection_state(host_id) {
            Some(HostConnectionState::Connected { .. }) => palette.success,
            Some(
                HostConnectionState::Connecting { .. }
                | HostConnectionState::Bootstrapping { .. }
                | HostConnectionState::Authenticating
                | HostConnectionState::Reconnecting { .. },
            ) => palette.warning,
            Some(HostConnectionState::Failed { .. }) => palette.danger,
            Some(HostConnectionState::Disconnected) | None => palette.text_dim,
        },
    }
}

pub(in crate::surface) fn host_status_label(state: &WorkbenchState, host_id: &HostId) -> String {
    match host_id {
        HostId::Local => "This computer".to_owned(),
        HostId::Remote(_) => match state.host_connection_state(host_id) {
            Some(HostConnectionState::Connected {
                rtt_ms: Some(ms), ..
            }) => format!("Connected · {ms} ms"),
            Some(HostConnectionState::Connected { rtt_ms: None, .. }) => "Connected".to_owned(),
            Some(
                HostConnectionState::Connecting { .. }
                | HostConnectionState::Bootstrapping { .. }
                | HostConnectionState::Authenticating
                | HostConnectionState::Reconnecting { .. },
            ) => "Connecting…".to_owned(),
            Some(HostConnectionState::Failed { .. }) => "Error · cached".to_owned(),
            Some(HostConnectionState::Disconnected) | None => "Offline · cached".to_owned(),
        },
    }
}

pub(in crate::surface) fn host_status_dot(color: Hsla) -> impl IntoElement {
    div()
        .size(px(6.0))
        .rounded(px(3.0))
        .flex_shrink_0()
        .bg(color)
}

pub(in crate::surface) fn render_host_switcher_card(
    id_prefix: &'static str,
    state: &Entity<WorkbenchState>,
    on_close: Rc<dyn Fn(&mut App)>,
    palette: &SagePalette,
    cx: &mut App,
) -> AnyElement {
    let snap = state.read(cx);
    let active_host = snap.active_host_id();
    let local_name = snap.local_device_name().to_owned();
    let hosts: Vec<(Option<HostId>, String, String, String, Hsla)> = snap
        .hosts
        .records
        .iter()
        .map(|rec| {
            if let Ok(iid) = HostInstanceId::parse(&rec.host_id) {
                let hid = HostId::Remote(iid);
                let sub = format!(
                    "{} · {}",
                    rec.display_name_hint(),
                    host_status_label(snap, &hid)
                );
                let dot = host_status_dot_color(snap, &hid, palette);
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

    let mut card = popover_surface(palette).w(px(276.0)).gap(px(2.0)).child(
        div()
            .px(px(8.0))
            .py(px(4.0))
            .text_size(px(11.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(palette.text_muted)
            .child("Active host"),
    );

    let (st_local, close_local) = (state.clone(), on_close.clone());
    card = card.child(
        host_row(
            format!("{id_prefix}-local"),
            AssetIcon::Laptop,
            palette.success,
            local_name,
            "This computer".to_owned(),
            active_host.is_local(),
            palette,
        )
        .on_click(move |_, _, cx| {
            close_local(cx);
            st_local.update(cx, |s, cx| s.switch_host(HostId::Local, cx));
        }),
    );

    if !hosts.is_empty() {
        card = card.child(
            div()
                .px(px(8.0))
                .pt(px(6.0))
                .pb(px(2.0))
                .text_size(px(10.5))
                .text_color(palette.text_dim)
                .child("Remote hosts"),
        );
        for (hid, raw_id, name, sub, dot) in hosts {
            let (st_h, close_h) = (state.clone(), on_close.clone());
            let selected = hid.is_some_and(|h| active_host == h);
            let click_id = raw_id.clone();
            card = card.child(
                host_row(
                    format!("{id_prefix}-{raw_id}"),
                    AssetIcon::Cpu,
                    dot,
                    name,
                    sub,
                    selected,
                    palette,
                )
                .on_click(move |_, _, cx| {
                    close_h(cx);
                    st_h.update(cx, |s, cx| {
                        s.select_or_connect_saved_host(click_id.clone(), cx);
                    });
                }),
            );
        }
    }

    let add_id = format!("{id_prefix}-add-host");
    let mgr_id = format!("{id_prefix}-manage-hosts");
    let (add_sel, mgr_sel) = (add_id.clone(), mgr_id.clone());
    let (st_add, close_add) = (state.clone(), on_close.clone());
    let (st_mgr, close_mgr) = (state.clone(), on_close);
    card.child(crate::ui::menu_separator(palette))
        .child(
            popover_menu_row_shell(SharedString::from(add_id), palette)
                .debug_selector(move || add_sel.clone())
                .on_click(move |_, _, cx| {
                    close_add(cx);
                    st_add.update(cx, |s, cx| s.open_add_remote_host_settings(cx));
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
            popover_menu_row_shell(SharedString::from(mgr_id), palette)
                .debug_selector(move || mgr_sel.clone())
                .on_click(move |_, _, cx| {
                    close_mgr(cx);
                    st_mgr.update(cx, |s, cx| {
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

fn host_row(
    id: String,
    icon: AssetIcon,
    dot_color: Hsla,
    name: String,
    sub: String,
    selected: bool,
    palette: &SagePalette,
) -> gpui::Stateful<gpui::Div> {
    let sel = id.clone();
    popover_menu_row_shell(SharedString::from(id), palette)
        .debug_selector(move || sel.clone())
        .h(px(38.0))
        .when(selected, |row| row.bg(palette.row_selected))
        .child(Icon::new(icon).size(px(14.0)).text_color(if selected {
            palette.text_primary
        } else {
            palette.text_muted
        }))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    h_flex()
                        .gap(px(6.0))
                        .items_center()
                        .child(host_status_dot(dot_color))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(px(12.0))
                                .font_weight(if selected {
                                    FontWeight::MEDIUM
                                } else {
                                    FontWeight::NORMAL
                                })
                                .text_color(palette.text_primary)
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
                    .size(px(13.0))
                    .text_color(palette.accent),
            )
        })
}

trait RemoteRecordHint {
    fn display_name_hint(&self) -> &'static str;
}

impl RemoteRecordHint for sage_workbench_store::RemoteHostRecord {
    fn display_name_hint(&self) -> &'static str {
        match self.os_kind {
            Some(sage_workbench_store::RemoteHostOsKind::MacOs) => "macOS",
            Some(sage_workbench_store::RemoteHostOsKind::Windows) => "Windows",
            _ => "Linux",
        }
    }
}

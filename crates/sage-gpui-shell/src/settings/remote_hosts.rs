//! Calm summary-card `Settings -> Remote hosts` layout (`Computers` + `Sharing`):
//! tucks SSH/Tailscale discovery inside `+ Add host` and sharing + advanced connection defaults
//! inside `Review…` without dropping any real action.

mod discovery;
mod format;
mod host_card_rows;
mod host_cards;
mod host_connection;
mod host_form;
mod ops;
mod ops_prefs;
mod pairing_panel;
mod prefs_card;
mod sharing_card;
mod state;

use gpui::{
    AnyElement, App, ClickEvent, Context, Div, InteractiveElement as _, IntoElement, ParentElement,
    Role, SharedString, Stateful, StatefulInteractiveElement as _, Styled, Window,
    prelude::FluentBuilder, px,
};
use gpui_component::{IconName, StyledExt as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use crate::settings::{SettingsView, ui};
use sage_gpui_core::theme::{SagePalette, ui_px};
pub(super) use state::RemoteHostsSettingsState;

pub(super) fn render_remote_hosts(
    view: &SettingsView,
    p: SagePalette,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let local_name = view.state.read(cx).local_device_name().to_owned();
    let sharing = view.remote_hosts.sharing;
    let sharing_status = view.state.read(cx).runtime.sharing_status();
    let sharing_open = view.remote_hosts.sharing_open;
    let add_open = view.remote_hosts.form_open || view.remote_hosts.pair_open;

    let this_device_row = ui::icon_setting_row(
        AssetIcon::Laptop,
        "This device",
        local_name,
        p,
        ui::status_dot_label(p.success, "Local · Connected", p.success),
    );

    let connect_row = ui::icon_setting_row(
        AssetIcon::Cpu,
        "Connect to a computer",
        "Add an SSH host, import from ~/.ssh/config, or pair a Tailscale peer.",
        p,
        ui::action_button(
            "remote-hosts-header-add",
            if add_open { "Close" } else { "Add host" },
            if add_open {
                IconName::Close
            } else {
                IconName::Plus
            },
            false,
            p,
            cx.listener(move |this, _, window, cx| {
                if add_open {
                    this.remote_hosts.form_open = false;
                    this.remote_hosts.pair_open = false;
                    cx.notify();
                } else {
                    this.remote_hosts.open_add_form(window, cx);
                    this.show_remote_form(cx);
                }
            }),
        ),
    );

    let prefs_open = view.remote_hosts.prefs_open;
    let computers_card = ui::linear_card(p)
        .child(this_device_row)
        .child(ui::divider(p))
        .child(connect_row)
        .child(ui::divider(p))
        .child(ui::disclosure_bar(
            "remote-defaults-toggle",
            "Connection defaults",
            None,
            prefs_open,
            p,
            cx.listener(|this, _, _, cx| {
                this.remote_hosts.prefs_open = !this.remote_hosts.prefs_open;
                cx.notify();
            }),
        ));

    let sharing_summary = if sharing.is_shared {
        let count = sharing_status.devices.len();
        if count == 0 {
            "Sharing enabled · SSH access active, no paired Tailscale devices yet.".to_owned()
        } else {
            let plural = if count == 1 { "" } else { "s" };
            format!("Sharing enabled · {count} paired device{plural}.")
        }
    } else {
        "Off · Only local sessions can access this computer.".to_owned()
    };

    let sharing_summary_card = ui::linear_card(p).child(ui::icon_setting_row(
        AssetIcon::CloudUpload,
        "Share this computer",
        sharing_summary,
        p,
        ui::action_button(
            "remote-sharing-review",
            if sharing_open { "Hide" } else { "Review…" },
            if sharing_open {
                IconName::ChevronUp
            } else {
                IconName::ChevronRight
            },
            false,
            p,
            cx.listener(|this, _, _, cx| {
                this.remote_hosts.sharing_open = !this.remote_hosts.sharing_open;
                cx.notify();
            }),
        ),
    ));

    v_flex()
        .id("settings-section-remote-hosts")
        .w_full()
        .min_w_0()
        .gap(px(24.0))
        .child(ui::page_header_with_actions(
            "Remote hosts",
            "Connect to other computers over SSH or Tailscale, or share this one.",
            p,
            ui::icon_action_button(
                "remote-hosts-refresh",
                IconName::RefreshCw,
                "Refresh remote hosts",
                false,
                p,
                cx.listener(|this, _, _, cx| this.refresh_remote_hosts_section(cx)),
            ),
        ))
        .child(ui::card_section("Computers", None, computers_card, p))
        .when(prefs_open, |col| {
            col.child(prefs_card::render_global_prefs(view, p, cx))
        })
        .when(!view.remote_hosts.hosts.is_empty(), |col| {
            col.child(host_cards::render_configured_hosts(view, p, cx))
        })
        .when(view.remote_hosts.form_open, |col| {
            col.child(host_form::render_host_form(view, p, cx))
        })
        .when(view.remote_hosts.pair_open, |col| {
            col.child(pairing_panel::render_pairing_panel(view, p, cx))
        })
        .when(add_open, |col| {
            col.child(discovery::render_ssh_discovery(view, p, cx))
                .child(discovery::render_tailscale_discovery(view, p, cx))
        })
        .child(ui::card_section("Sharing", None, sharing_summary_card, p))
        .when(sharing_open, |col| {
            col.child(sharing_card::render_sharing(view, p, cx))
        })
        .into_any_element()
}

pub(super) fn accessible_subtle_button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    aria_label: impl Into<SharedString>,
    palette: SagePalette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let id = id.into();
    let selector = id.clone();
    let label = label.into();
    let aria_label = aria_label.into();
    h_flex()
        .id(id)
        .debug_selector(move || selector.to_string())
        .role(Role::Button)
        .aria_label(aria_label)
        .tab_index(0)
        .h(px(26.0))
        .px(px(9.0))
        .items_center()
        .flex_shrink_0()
        .whitespace_nowrap()
        .rounded(px(6.0))
        .bg(if palette.is_dark {
            palette.card
        } else {
            palette.window
        })
        .border_1()
        .border_color(palette.hairline_strong)
        .text_size(ui_px(11.5))
        .font_medium()
        .text_color(palette.text_secondary)
        .cursor_pointer()
        .focus_visible(move |s| s.border_color(palette.accent))
        .hover(move |s| s.bg(palette.row_hover).text_color(palette.text_primary))
        .on_click(on_click)
        .child(label)
}

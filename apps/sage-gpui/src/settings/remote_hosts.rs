//! `Settings -> Remote Hosts` section wiring (`M2b`).

mod discovery;
mod format;
mod host_card_rows;
mod host_cards;
mod host_form;
mod ops;
mod ops_prefs;
mod pairing_panel;
mod prefs_card;
mod state;

use gpui::{
    AnyElement, App, ClickEvent, Context, Div, InteractiveElement as _, IntoElement, ParentElement,
    Role, SharedString, Stateful, StatefulInteractiveElement as _, Styled, Window, div,
    prelude::FluentBuilder, px,
};
use gpui_component::{IconName, StyledExt as _, h_flex, v_flex};

use crate::settings::{SettingsView, ui};
use crate::theme::{SagePalette, ui_px};
pub(super) use state::RemoteHostsSettingsState;

pub(super) fn render_remote_hosts(
    view: &SettingsView,
    p: SagePalette,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let actions = h_flex()
        .flex_wrap()
        .gap(px(8.0))
        .child(ui::action_button(
            "remote-hosts-refresh",
            "Refresh",
            IconName::RefreshCw,
            false,
            p,
            cx.listener(|this, _, _, cx| this.refresh_remote_hosts_section(cx)),
        ))
        .child(ui::action_button(
            "remote-hosts-header-add",
            "Add Host",
            IconName::Plus,
            false,
            p,
            cx.listener(|this, _, window, cx| {
                this.remote_hosts.open_add_form(window, cx);
                cx.notify();
            }),
        ));

    v_flex()
        .id("settings-section-remote-hosts")
        .w_full()
        .min_w_0()
        .gap(px(20.0))
        .child(ui::page_header_with_actions(
            "Remote Hosts",
            "Connect to your other computers over SSH or Tailscale, and choose what agents may do there.",
            p,
            actions,
        ))
        .when_some(view.remote_hosts.feedback.clone(), |col, (is_err, msg)| {
            let (bg, fg) = if is_err {
                (p.danger_surface, p.danger)
            } else {
                (p.accent_surface, p.accent_text)
            };
            col.child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .px(px(12.0))
                    .py(px(8.0))
                    .rounded(px(8.0))
                    .bg(bg)
                    .child(div().text_size(ui_px(12.5)).text_color(fg).child(msg))
                    .child(accessible_subtle_button(
                        "remote-hosts-feedback-dismiss",
                        "Dismiss",
                        "Dismiss feedback",
                        p,
                        cx.listener(|this, _, _, cx| {
                            this.remote_hosts.feedback = None;
                            cx.notify();
                        }),
                    )),
            )
        })
        .when(view.remote_hosts.form_open, |col| {
            col.child(host_form::render_host_form(view, p, cx))
        })
        .when(view.remote_hosts.pair_open, |col| {
            col.child(pairing_panel::render_pairing_panel(view, p, cx))
        })
        .child(prefs_card::render_global_prefs(view, p, cx))
        .child(host_cards::render_configured_hosts(view, p, cx))
        .child(discovery::render_ssh_discovery(view, p, cx))
        .child(discovery::render_tailscale_discovery(view, p, cx))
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

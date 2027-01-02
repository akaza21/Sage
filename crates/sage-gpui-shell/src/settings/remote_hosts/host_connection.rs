//! How a saved computer is reached: its addresses, and what went wrong when it is not.

use gpui::{
    AnyElement, Context, Div, InteractiveElement as _, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement as _, Styled, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{IconName, StyledExt as _, h_flex};
use sage_host_protocol::route::HostConnectionState;
use sage_workbench_store::RemoteHostRecord;

use super::format::route_kind_and_target;
use crate::settings::rows::copy_button;
use crate::settings::{SettingsView, ui};
use sage_gpui_chat::agent::chat_pane::format::format_relative_clock;
use sage_gpui_core::runtime::{friendly_connect_error, to_wire_route};
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::ui::{KeyboardStop as _, icon_button, tinted_icon, words};

pub(super) fn render_trouble(
    idx: usize,
    rec: &RemoteHostRecord,
    state: &HostConnectionState,
    tries_again: bool,
    p: SagePalette,
    cx: &Context<SettingsView>,
) -> Option<Div> {
    let (raw, next) = match state {
        HostConnectionState::Failed { error } => (
            error.to_string(),
            tries_again.then(|| "Sage keeps trying.".to_owned()),
        ),
        HostConnectionState::Reconnecting {
            last_error,
            next_retry_ms,
        } => {
            let next = match next_retry_ms.div_ceil(1000) {
                0 => "Sage is connecting again.".to_owned(),
                secs => format!("Sage tries again within {secs} s."),
            };
            (last_error.to_string(), Some(next))
        }
        HostConnectionState::Disconnected => {
            let seen = format_relative_clock(rec.last_seen_ms?);
            let line = format!("Last connected: {}", seen.to_lowercase());
            return Some(words(11.5, p.text_muted, line));
        }
        _ => return None,
    };
    let reason = friendly_connect_error(&rec.display_name, &raw);
    let seen = rec.last_seen_ms.map(format_relative_clock);
    let details = format!(
        "Host: {}\nLast connected: {}\nError: {raw}",
        rec.display_name,
        seen.as_deref().unwrap_or("never"),
    );
    Some(
        h_flex()
            .w_full()
            .min_w_0()
            .items_start()
            .justify_between()
            .gap(px(10.0))
            .px(px(10.0))
            .py(px(7.0))
            .rounded(px(8.0))
            .bg(p.fill_soft)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(ui_px(12.0))
                    .text_color(p.text_secondary)
                    .child(reason)
                    .children(next),
            )
            .child(copy_button(
                format!("remote-host-copy-error-{idx}"),
                "Copy details",
                details,
                "Copied the details",
                p,
                cx,
            )),
    )
}

pub(super) fn render_routes_row(
    idx: usize,
    rec: &RemoteHostRecord,
    state: &HostConnectionState,
    p: SagePalette,
    mono: &SharedString,
    cx: &Context<SettingsView>,
) -> AnyElement {
    let in_use = match state {
        HostConnectionState::Connected { active_route, .. } => Some(active_route),
        _ => None,
    };
    let can_remove = rec.routes.len() > 1;
    h_flex()
        .w_full()
        .min_w_0()
        .flex_wrap()
        .gap(px(6.0))
        .children(rec.routes.iter().enumerate().map(|(r_idx, route)| {
            let (kind, target) = route_kind_and_target(route);
            let is_in_use = in_use.is_some() && to_wire_route(route).ok().as_ref() == in_use;
            let id = format!("remote-host-route-{idx}-{r_idx}");
            let label = format!("Remove the address {target}");
            let remove = can_remove.then(|| {
                let (host, route) = (rec.host_id.clone(), route.clone());
                icon_button(
                    format!("{id}-remove"),
                    tinted_icon(IconName::Close, 11.0, p.text_muted),
                    label,
                )
                .size(px(18.0))
                .keyboard_stop(&p)
                .hover(move |style| style.bg(p.row_hover))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.change_saved_host(&host, cx, |rec| {
                        rec.routes.retain(|kept| *kept != route);
                    });
                }))
            });
            h_flex()
                .id(SharedString::from(id))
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
                        .child(format!("#{}", r_idx + 1)),
                )
                .child(words(11.0, p.text_secondary, kind))
                .child(
                    words(11.0, p.text_primary, target)
                        .max_w(px(260.0))
                        .truncate()
                        .font_family(mono.clone()),
                )
                .when(is_in_use && can_remove, |chip| {
                    chip.child(ui::status_badge("In use", p.fill_soft, p.success))
                })
                .children(remove)
        }))
        .into_any_element()
}
